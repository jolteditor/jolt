// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/components/JBList.java
// - platform/util/ui/src/com/intellij/util/ui/JBUI.java (CurrentTheme.List.Selection)
// - platform/platform-api/src/com/intellij/ui/components/JBScrollPane.java
// - platform/platform-api/src/com/intellij/ui/IdeBorderFactory.java (createBorder)

//! A single-selection list in a scroll pane (`JBList` in a `JBScrollPane`), its rows drawn by a
//! renderer: Swing's `DefaultListCellRenderer` by default, a label inside a one-pixel empty border.

use gpui::{
    AnyElement, App, Context, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, Window, actions, div, px,
};

use crate::ActiveTheme as _;

actions!(jb_list, [SelectPreviousRow, SelectNextRow]);

const KEY_CONTEXT: &str = "JBList";

/// `DefaultListCellRenderer.noFocusBorder`: an `EmptyBorder(1, 1, 1, 1)` around the label.
pub const CELL_BORDER: f32 = 1.;

/// `JList.getVisibleRowCount`'s default.
pub const VISIBLE_ROW_COUNT: usize = 8;

/// The keys of every list (`BasicListUI`'s input map: `selectPreviousRow`, `selectNextRow`).
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("up", SelectPreviousRow, Some(KEY_CONTEXT)), KeyBinding::new("down", SelectNextRow, Some(KEY_CONTEXT))]);
}

/// The selection changed (`ListSelectionListener.valueChanged`).
pub struct ListSelectionChanged(pub Option<usize>);

/// Draws a row: its index, whether it is selected and whether the list has the focus.
type Renderer = dyn Fn(usize, bool, bool, &mut Window, &mut App) -> AnyElement;

pub struct JbList {
    rows: usize,
    selected: Option<usize>,
    row_height: f32,
    renderer: Box<Renderer>,
    focus_handle: FocusHandle,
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
        renderer: impl Fn(usize, bool, bool, &mut Window, &mut App) -> AnyElement + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        Self { rows, selected: None, row_height, renderer: Box::new(renderer), focus_handle: cx.focus_handle() }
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

    /// `JList.getPreferredScrollableViewportSize` in a vertical list: `VISIBLE_ROW_COUNT` rows of
    /// the first row's height, as wide as `width` (the widest row); with no rows, 256 by 16 each.
    pub fn preferred_viewport_height(&self) -> f32 {
        if self.rows == 0 { 16. * VISIBLE_ROW_COUNT as f32 } else { self.row_height * VISIBLE_ROW_COUNT as f32 }
    }

    fn select_previous(&mut self, _: &SelectPreviousRow, _: &mut Window, cx: &mut Context<Self>) {
        let row = self.selected.map_or(0, |row| row.saturating_sub(1));
        self.select(Some(row), cx);
    }

    fn select_next(&mut self, _: &SelectNextRow, _: &mut Window, cx: &mut Context<Self>) {
        let row = self.selected.map_or(0, |row| (row + 1).min(self.rows.saturating_sub(1)));
        self.select(Some(row), cx);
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

/// `JBUI.CurrentTheme.List.Selection.foreground`.
pub fn selection_foreground(theme: &crate::Theme, focused: bool) -> gpui::Hsla {
    let key = if focused { "List.selectionForeground" } else { "List.selectionInactiveForeground" };
    theme.color_or(key, 0xDFE1E5)
}

impl Render for JbList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus_handle.contains_focused(window, cx);
        let theme = cx.theme();
        let background = theme.color_or("List.background", 0x2B2D30);
        // `IdeBorderFactory.createBorder()`: a `SideBorder` of `JBColor.border()` on every side.
        let border = theme.color_or("Borders.color", 0x393B40);
        let rows: Vec<AnyElement> = (0..self.rows)
            .map(|row| {
                let selected = self.selected == Some(row);
                let content = (self.renderer)(row, selected, focused, window, cx);
                let theme = cx.theme();
                div()
                    .id(("jb-list-row", row))
                    .h(px(self.row_height))
                    .w_full()
                    .flex()
                    .items_center()
                    .when(selected, |d| d.bg(selection_background(theme, focused)))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus_handle, cx);
                            this.select(Some(row), cx);
                        }),
                    )
                    .child(content)
                    .into_any_element()
            })
            .collect();
        div()
            .id("jb-list")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::select_previous))
            .on_action(cx.listener(Self::select_next))
            .size_full()
            .border_1()
            .border_color(border)
            .bg(background)
            .overflow_y_scroll()
            .children(rows)
    }
}

use gpui::prelude::FluentBuilder as _;
