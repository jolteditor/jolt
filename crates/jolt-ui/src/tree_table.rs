// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/treeStructure/treetable/TreeTable.java
// - platform/platform-api/src/com/intellij/ui/treeStructure/treetable/TreeTableTree.java
// - platform/platform-api/src/com/intellij/ui/treeStructure/treetable/TreeTableCellRenderer.java

//! A table whose first column is a tree (`TreeTable`): a row for each node that shows, with its arrow and indents before the
//! first cell, and further cells in the columns after it. It is a [`Table`] in everything else: its header, its selection by
//! rows, its hints for cells cut off at their column's edge and its speed search.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, ParentElement as _, Render, Styled as _, Subscription, Window, div, px,
};

use crate::speed_search::SpeedSearchHost as _;
use crate::table::{CellState, Table, TableColumn, TableEvent, TableLook};
use crate::tree::{self, CellPainter, TreeId, TreeLayout, TreeNode, TreeRow, row_path};

/// The column that is the tree.
pub const TREE_COLUMN: usize = 0;

pub enum TreeTableEvent<T> {
    /// The selected rows changed.
    SelectionChanged,
    /// A node was expanded or collapsed.
    ExpansionChanged(T),
    /// A press and release on a cell, after the selection the press made: its node, its column and how many clicks it is in a
    /// row.
    Clicked { id: T, column: usize, count: usize },
}

struct Nodes<T> {
    roots: Vec<TreeNode<T>>,
    expanded: HashSet<T>,
    rows: Vec<TreeRow<T>>,
}

pub struct TreeTable<T: TreeId> {
    table: Entity<Table>,
    nodes: Rc<RefCell<Nodes<T>>>,
    /// The press under way is the second of two on an arrow, which toggled the node already.
    on_arrow: bool,
    _subscription: Subscription,
}

impl<T: TreeId> EventEmitter<TreeTableEvent<T>> for TreeTable<T> {}

impl<T: TreeId> Focusable for TreeTable<T> {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.table.read(cx).focus_handle(cx)
    }
}

/// The tree in its column: a tree without a border (`TreeTableTree.updateUI`), its rows the table's.
fn layout(cx: &App) -> TreeLayout {
    TreeLayout { inset_left: 0., ..TreeLayout::from_theme(cx) }
}

impl<T: TreeId> TreeTable<T> {
    /// A tree table whose cells `renderer` draws, given the node's row, the column and the cell's state. The tree's cell starts
    /// after the row's indents and arrow, with the width left there.
    pub fn new(
        columns: Vec<TableColumn>,
        renderer: impl Fn(&TreeRow<T>, usize, CellState, &mut Window, &mut App) -> CellPainter + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let nodes = Rc::new(RefCell::new(Nodes { roots: Vec::new(), expanded: HashSet::new(), rows: Vec::new() }));
        let this = cx.weak_entity();
        let shown = nodes.clone();
        let paint = move |index: usize, column: usize, mut state: CellState, window: &mut Window, cx: &mut App| -> CellPainter {
            let Some(row) = shown.borrow().rows.get(index).cloned() else { return Rc::new(|_, _| div().into_any_element()) };
            if column != TREE_COLUMN {
                return renderer(&row, column, state, window, cx);
            }
            let layout = layout(cx);
            let left = layout.renderer_x(row.depth);
            state.width = (state.width - left).max(0.);
            let cell = renderer(&row, column, state, window, cx);
            let this = this.clone();
            Rc::new(move |window, cx| {
                let arrow = (!row.leaf).then(|| {
                    let (this, id) = (this.clone(), row.id.clone());
                    tree::expand_control(index, &layout, &row, layout.row_height).on_mouse_down(
                        MouseButton::Left,
                        move |event: &MouseDownEvent, _, cx| {
                            _ = this.update(cx, |this, cx| this.arrow_pressed(&id, event.click_count, cx));
                        },
                    )
                });
                let cell = div().absolute().top_0().bottom_0().left(px(left)).right_0().child(cell(window, cx));
                div().relative().size_full().children(arrow).child(cell).into_any_element()
            })
        };
        let table = cx.new(|cx| {
            let mut table = Table::new(columns, paint, cx);
            table.set_look(TableLook { row_height: Some(layout(cx).row_height), arrows_in_cells: false, ..Default::default() });
            // `JTable`'s own selection mode, which a tree table keeps.
            table.set_multiple_selection();
            table
        });
        let _subscription = cx.subscribe(&table, Self::table_event);
        Self { table, nodes, on_arrow: false, _subscription }
    }

    /// The table, for what is a table's: its selection, its empty text, its menu, whether it is enabled.
    pub fn table(&self) -> &Entity<Table> {
        &self.table
    }

    /// `change`s how the table looks; its rows keep the tree's height.
    pub fn change_look(&mut self, change: impl FnOnce(&mut TableLook), cx: &mut Context<Self>) {
        let mut look = TableLook { row_height: Some(layout(cx).row_height), arrows_in_cells: false, ..Default::default() };
        change(&mut look);
        self.table.update(cx, |table, cx| {
            table.set_look(look);
            cx.notify();
        });
    }

    /// The cells' renderers' preferred widths, by which a cell cut off at its column's edge shows whole in a hint. The tree's
    /// is without its indents.
    pub fn set_cell_width(&mut self, width: impl Fn(&TreeRow<T>, usize, &mut Window, &mut App) -> f32 + 'static, cx: &mut Context<Self>) {
        let nodes = self.nodes.clone();
        self.table.update(cx, |table, _| {
            table.set_cell_width(move |index, column, window, cx| {
                let Some(row) = nodes.borrow().rows.get(index).cloned() else { return 0. };
                let left = if column == TREE_COLUMN { layout(cx).renderer_x(row.depth) } else { 0. };
                left + width(&row, column, window, cx)
            });
        });
    }

    /// What is copied of a selected row, told its ancestors from the top, then itself.
    pub fn set_copied_text(&mut self, text: impl Fn(&[T], &App) -> String + 'static, cx: &mut Context<Self>) {
        let nodes = self.nodes.clone();
        self.table.update(cx, |table, _| {
            table.set_copied_text(move |index, cx| {
                let nodes = nodes.borrow();
                (index < nodes.rows.len()).then(|| text(&row_path(&nodes.rows, index), cx))
            });
        });
    }

    /// Typing over the table searches the nodes that show (`TreeTableSpeedSearch`).
    pub fn set_search_text(&mut self, text: impl Fn(&T) -> String + 'static, cx: &mut Context<Self>) {
        let nodes = self.nodes.clone();
        self.table.update(cx, |table, _| table.set_search_text(move |index, _| nodes.borrow().rows.get(index).map(|row| text(&row.id))));
    }

    /// The tree's top nodes, under a root that doesn't show (`setRootVisible(false)`). Nodes that were expanded or selected
    /// stay so.
    pub fn set_roots(&mut self, roots: Vec<TreeNode<T>>, cx: &mut Context<Self>) {
        self.nodes.borrow_mut().roots = roots;
        self.update_rows(None, cx);
    }

    pub fn rows(&self) -> Vec<TreeRow<T>> {
        self.nodes.borrow().rows.clone()
    }

    pub fn is_expanded(&self, id: &T) -> bool {
        self.nodes.borrow().expanded.contains(id)
    }

    /// Expands or collapses a node, and with it those under it.
    pub fn set_expanded(&mut self, id: &T, expanded: bool, cx: &mut Context<Self>) {
        let (changed, under) = {
            let nodes = &mut *self.nodes.borrow_mut();
            let changed = if expanded { nodes.expanded.insert(id.clone()) } else { nodes.expanded.remove(id) };
            let node = tree::find(&nodes.roots, id).filter(|_| changed && !expanded);
            let under = node.map(|node| tree::expanded_under(node, &nodes.expanded)).unwrap_or_default();
            nodes.expanded.retain(|id| !under.contains(id));
            (changed, under)
        };
        if changed {
            self.update_rows((!expanded).then_some(id), cx);
            for id in under.into_iter().chain([id.clone()]) {
                cx.emit(TreeTableEvent::ExpansionChanged(id));
            }
        }
    }

    fn toggle(&mut self, id: &T, cx: &mut Context<Self>) {
        self.set_expanded(id, !self.is_expanded(id), cx);
    }

    /// Makes the rows anew. The selection stays with its nodes, and moves to `collapsed` from those under it
    /// (`JTree.removeDescendantSelectedPaths`).
    fn update_rows(&mut self, collapsed: Option<&T>, cx: &mut Context<Self>) {
        let before = {
            let mut nodes = self.nodes.borrow_mut();
            let rows = tree::visible_rows(&nodes.roots, 1, &nodes.expanded);
            std::mem::replace(&mut nodes.rows, rows)
        };
        let nodes = self.nodes.borrow();
        let place = |id: &T| nodes.rows.iter().position(|row| &row.id == id);
        let under = collapsed.and_then(|id| {
            let start = before.iter().position(|row| &row.id == id)?;
            let count = before[start + 1..].iter().take_while(|row| row.depth > before[start].depth).count();
            Some((place(id)?, start + 1..start + 1 + count))
        });
        self.table.update(cx, |table, cx| {
            table.change_rows(
                nodes.rows.len(),
                |row| match &under {
                    Some((place, hidden)) if hidden.contains(&row) => Some(*place),
                    _ => place(&before.get(row)?.id),
                },
                cx,
            );
        });
        cx.notify();
    }

    /// The selected nodes, from the first.
    pub fn selected(&self, cx: &App) -> Vec<T> {
        let nodes = self.nodes.borrow();
        self.table.read(cx).selection().rows().filter_map(|row| nodes.rows.get(row)).map(|row| row.id.clone()).collect()
    }

    /// Selects a node that shows, or none.
    pub fn select(&mut self, id: Option<&T>, cx: &mut Context<Self>) {
        let row = id.and_then(|id| self.nodes.borrow().rows.iter().position(|row| &row.id == id));
        self.table.update(cx, |table, cx| table.select(row, cx));
    }

    /// The press goes on to the table, which selects the row (`editCellAt`, where the tree gets the table's press).
    fn arrow_pressed(&mut self, id: &T, click_count: usize, cx: &mut Context<Self>) {
        if self.table.read(cx).is_enabled() {
            self.on_arrow = click_count == 2;
            self.toggle(id, cx);
        }
    }

    fn table_event(&mut self, _: Entity<Table>, event: &TableEvent, cx: &mut Context<Self>) {
        let row = |row: usize| self.nodes.borrow().rows.get(row).cloned();
        match event {
            TableEvent::SelectionChanged(_) => cx.emit(TreeTableEvent::SelectionChanged),
            // `toggleClickCount` 2, for the tree's own cells.
            TableEvent::DoublePressed(index) => {
                let node = row(*index);
                if !std::mem::take(&mut self.on_arrow)
                    && self.table.read(cx).selected_column() == Some(TREE_COLUMN)
                    && let Some(node) = node.filter(|node| !node.leaf)
                {
                    self.toggle(&node.id, cx);
                }
            }
            TableEvent::Clicked { row: index, count, .. } => {
                if let Some((node, column)) = row(*index).zip(self.table.read(cx).selected_column()) {
                    cx.emit(TreeTableEvent::Clicked { id: node.id, column, count: *count });
                }
            }
            _ => {}
        }
    }

    /// `TreeTable.TreeAction`: with one row selected, Left and Right are the tree's `selectParent` and `selectChild`, with
    /// Shift too (`selectParentExtendSelection` and `selectChildExtendSelection`, after which the row that leads is the one
    /// selected).
    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        if !matches!(key, "left" | "right") || (modifiers.modified() && modifiers != gpui::Modifiers::shift()) {
            return;
        }
        cx.stop_propagation();
        let index = self.table.update(cx, |table, cx| {
            table.hide_search(cx);
            table.selection().single_row().filter(|_| table.is_enabled())
        });
        let Some((index, row)) = index.and_then(|index| Some((index, self.nodes.borrow().rows.get(index)?.clone()))) else { return };
        let to = match key {
            "right" if !row.leaf && !row.expanded => return self.set_expanded(&row.id, true, cx),
            "right" => (index + 1 < self.nodes.borrow().rows.len()).then_some(index + 1),
            _ if row.expanded => return self.set_expanded(&row.id, false, cx),
            _ => tree::row_above(&self.nodes.borrow().rows, index),
        };
        if to.is_some() {
            self.table.update(cx, |table, cx| table.select(to, cx));
        }
    }
}

impl<T: TreeId> Render for TreeTable<T> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().on_key_down(cx.listener(Self::key_down)).child(self.table.clone())
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext, point};

    use super::*;

    fn shown(cx: &mut TestAppContext) -> (Entity<TreeTable<&'static str>>, VisualTestContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            crate::table::bind_keys(cx);
        });
        let (table, mut cx) = cx.add_window_view(|_, cx| {
            let columns = ["Name", "Size"].map(|name| TableColumn::new(name, 100.));
            let mut table = TreeTable::new(columns.into(), |_, _, _, _, _| Rc::new(|_, _| div().into_any_element()), cx);
            let (leaf, branch) = (TreeNode::leaf, TreeNode::branch);
            let source = branch("src", vec![branch("editor", vec![leaf("caret.rs"), leaf("folding.rs")]), leaf("main.rs")]);
            table.set_roots(vec![source, branch("docs", vec![leaf("features.md")]), leaf("Cargo.toml")], cx);
            table.set_expanded(&"src", true, cx);
            table.set_expanded(&"editor", true, cx);
            table.change_look(|look| look.header = false, cx);
            table
        });
        cx.update(|window, cx| {
            let focus = table.focus_handle(cx);
            window.focus(&focus, cx);
        });
        cx.run_until_parked_with_frame();
        (table, cx)
    }

    #[gpui::test]
    fn the_selected_row_is_copied(cx: &mut TestAppContext) {
        let (table, mut cx) = shown(cx);
        table.update(&mut cx, |table, cx| {
            table.set_copied_text(|path, _| path.join(" | "), cx);
            table.select(Some(&"folding.rs"), cx);
        });
        cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-c" } else { "ctrl-c" });
        assert_eq!(cx.read(crate::clipboard::read).as_deref(), Some("src | editor | folding.rs"));
    }

    /// The rows that show, expanded ones with a dash and selected ones in brackets, as the reference's were written down.
    fn state(table: &Entity<TreeTable<&'static str>>, cx: &mut VisualTestContext) -> String {
        table.read_with(cx, |table, cx| {
            let selected = table.selected(cx);
            let row = |row: &TreeRow<&'static str>| {
                let text = format!("{}{}", row.id, if row.expanded { "-" } else { "" });
                if selected.contains(&row.id) { format!("[{text}]") } else { text }
            };
            table.rows().iter().map(row).collect::<Vec<_>>().join(" ")
        })
    }

    fn click(x: f32, row: usize, times: usize, cx: &mut VisualTestContext) {
        let position = point(px(x), px(row as f32 * 24. + 5.));
        for click_count in 1..=times {
            cx.simulate_event(MouseDownEvent { position, click_count, button: MouseButton::Left, ..Default::default() });
            cx.simulate_event(gpui::MouseUpEvent { position, click_count, button: MouseButton::Left, ..Default::default() });
            cx.run_until_parked_with_frame();
        }
    }

    #[gpui::test]
    fn presses_as_in_the_reference(cx: &mut TestAppContext) {
        let (table, mut cx) = shown(cx);
        let cx = &mut cx;
        assert_eq!(state(&table, cx), "src- editor- caret.rs folding.rs main.rs docs Cargo.toml");
        click(80., 3, 1, cx);
        assert_eq!(state(&table, cx), "src- editor- caret.rs [folding.rs] main.rs docs Cargo.toml");
        for (x, times, after) in [
            (10., 1, "[src] docs Cargo.toml"),
            (10., 1, "[src-] editor main.rs docs Cargo.toml"),
            (80., 2, "[src] docs Cargo.toml"),
            (80., 2, "[src-] editor main.rs docs Cargo.toml"),
            (10., 2, "[src-] editor main.rs docs Cargo.toml"),
        ] {
            click(x, 0, times, cx);
            assert_eq!(state(&table, cx), after);
        }
        // The second column is not the tree's.
        let second = table.read_with(cx, |table, cx| table.table.read(cx).column_width(0)) + 5.;
        click(second, 0, 2, cx);
        assert_eq!(state(&table, cx), "[src-] editor main.rs docs Cargo.toml");
    }

    #[gpui::test]
    fn keys_as_in_the_reference(cx: &mut TestAppContext) {
        let (table, mut cx) = shown(cx);
        let cx = &mut cx;
        table.update(cx, |table, cx| {
            table.set_expanded(&"editor", false, cx);
            table.select(Some(&"src"), cx);
        });
        for (key, after) in [
            ("right", "src- [editor] main.rs docs Cargo.toml"),
            ("right", "src- [editor-] caret.rs folding.rs main.rs docs Cargo.toml"),
            ("right", "src- editor- [caret.rs] folding.rs main.rs docs Cargo.toml"),
            ("left", "src- [editor-] caret.rs folding.rs main.rs docs Cargo.toml"),
            ("left", "src- [editor] main.rs docs Cargo.toml"),
            ("left", "[src-] editor main.rs docs Cargo.toml"),
            ("left", "[src] docs Cargo.toml"),
            ("down", "src [docs] Cargo.toml"),
            ("down", "src docs [Cargo.toml]"),
            ("left", "[src] docs Cargo.toml"),
            ("left", "[src] docs Cargo.toml"),
        ] {
            cx.simulate_keystrokes(key);
            assert_eq!(state(&table, cx), after, "{key}");
        }
    }

    /// `JTree.removeDescendantSelectedPaths`.
    #[gpui::test]
    fn a_collapsed_node_takes_the_selection_of_those_under_it(cx: &mut TestAppContext) {
        let (table, mut cx) = shown(cx);
        let cx = &mut cx;
        table.update(cx, |table, cx| {
            table.select(Some(&"folding.rs"), cx);
            table.set_expanded(&"src", false, cx);
        });
        assert_eq!(state(&table, cx), "[src] docs Cargo.toml");
        table.update(cx, |table, cx| {
            table.select(Some(&"Cargo.toml"), cx);
            table.set_expanded(&"src", true, cx);
        });
        assert_eq!(state(&table, cx), "src- editor main.rs docs [Cargo.toml]");
    }
}
