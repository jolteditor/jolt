// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/CheckboxTreeHelper.kt
// - platform/platform-api/src/com/intellij/ui/CheckboxTreeBase.kt

//! A tree whose rows have check boxes (`CheckboxTree`), a parent's showing whether its children agree.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement, Render,
    SharedString, StatefulInteractiveElement as _, Styled, Window, div, px,
};

use crate::checkbox::ICON_SIZE;
use crate::colored_text::{ColoredCell, Fragment};
use crate::tree::{Tree, TreeId, TreeLayout, TreeNode};
use crate::{ActiveTheme, icon};

/// The check box's width in a row (`ThreeStateCheckBox`).
pub const CHECKBOX_WIDTH: f32 = 24.;

/// A row's cell with its check box before it: checked, clear, or the third state for none. `listen` adds what the
/// box listens to.
pub fn checkbox_cell(checked: Option<bool>, cell: ColoredCell, row_height: f32, listen: impl FnOnce(Div) -> AnyElement) -> AnyElement {
    let checkbox_icon = match checked {
        Some(true) => "dark/checkBoxSelected.svg",
        Some(false) => "dark/checkBox.svg",
        None => "dark/checkBoxIndeterminateSelected.svg",
    };
    let checkbox =
        div().absolute().left_0().top(px((row_height - ICON_SIZE) / 2.)).size(px(ICON_SIZE)).child(icon(checkbox_icon).size(px(ICON_SIZE)));
    div()
        .relative()
        .size_full()
        .child(listen(checkbox))
        .child(div().absolute().top_0().bottom_0().left(px(CHECKBOX_WIDTH)).right_0().child(cell))
        .into_any_element()
}

/// What checking a node does to those above and below it (`CheckPolicy`).
#[derive(Clone, Copy, Debug)]
pub struct CheckPolicy {
    pub check_children: bool,
    pub uncheck_children: bool,
    pub check_parents: bool,
    pub uncheck_parents: bool,
}

/// Which nodes are checked (`CheckedTreeNode.isChecked`), as they are unless told otherwise.
struct Checks<T> {
    policy: CheckPolicy,
    roots: Vec<TreeNode<T>>,
    checked: HashMap<T, bool>,
}

fn path_to<'a, T: TreeId>(nodes: &'a [TreeNode<T>], id: &T) -> Option<Vec<&'a TreeNode<T>>> {
    nodes.iter().find_map(|node| {
        if node.id == *id {
            return Some(vec![node]);
        }
        let mut path = path_to(&node.children, id)?;
        path.insert(0, node);
        Some(path)
    })
}

impl<T: TreeId> Checks<T> {
    fn is_checked(&self, id: &T) -> bool {
        self.checked.get(id).copied().unwrap_or(true)
    }

    /// `getNodeStatus`: none if the node and those in it differ.
    fn status(&self, node: &TreeNode<T>) -> Option<bool> {
        let own = self.is_checked(&node.id);
        node.children.iter().all(|child| self.status(child) == Some(own)).then_some(own)
    }

    fn set_all(&mut self, nodes: &[TreeNode<T>], checked: bool) {
        for node in nodes {
            self.checked.insert(node.id.clone(), checked);
            self.set_all(&node.children, checked);
        }
    }

    /// `setNodeState`.
    fn set(&mut self, id: &T, checked: bool) {
        let Some(path) = path_to(&self.roots, id) else { return };
        let above: Vec<T> = path[..path.len() - 1].iter().map(|node| node.id.clone()).collect();
        let children = path[path.len() - 1].children.clone();
        self.checked.insert(id.clone(), checked);
        let policy = self.policy;
        let (parents, below) =
            if checked { (policy.check_parents, policy.check_children) } else { (policy.uncheck_parents, policy.uncheck_children) };
        if parents {
            self.checked.extend(above.into_iter().map(|parent| (parent, checked)));
        }
        if below {
            self.set_all(&children, checked);
        }
    }
}

/// `CheckboxTree`. It notifies when a box changes; the selection is the [`tree`](Self::tree)'s.
pub struct CheckboxTree<T: TreeId> {
    tree: Entity<Tree<T>>,
    checks: Rc<RefCell<Checks<T>>>,
}

impl<T: TreeId> CheckboxTree<T> {
    /// A tree of `roots`, all of them checked, with the texts that `text` gives.
    pub fn new(roots: Vec<TreeNode<T>>, policy: CheckPolicy, text: impl Fn(&T) -> SharedString + 'static, cx: &mut Context<Self>) -> Self {
        let checks = Rc::new(RefCell::new(Checks { policy, roots: roots.clone(), checked: HashMap::new() }));
        let (shown, view, text) = (checks.clone(), cx.weak_entity(), Rc::new(text));
        let search_text = text.clone();
        let tree = cx.new(|cx| {
            let cell = move |row: &crate::tree::TreeRow<T>, state: crate::tree::CellState, _: &mut Window, cx: &mut App| {
                let theme = cx.theme();
                let color = if state.selected && state.focused {
                    theme.color_or("Tree.selectionForeground", 0xDFE1E5)
                } else {
                    theme.color_or("Tree.foreground", 0xDFE1E5)
                };
                let cell = ColoredCell::new(state.row_height).append(Fragment::new(text(&row.id), color));
                let cell = crate::speed_search::highlight(cell, usize::MAX, state.speed_search.as_deref());
                let checks = shown.borrow();
                let status = path_to(&checks.roots, &row.id).and_then(|path| checks.status(path[path.len() - 1]));
                let (view, id, row_height) = (view.clone(), row.id.clone(), state.row_height);
                let painter: crate::tree::CellPainter = Rc::new(move |_, _| {
                    let (view, id) = (view.clone(), id.clone());
                    // `setupMouseListener`: the press selects the row, the click toggles its box.
                    checkbox_cell(status, cell.clone(), row_height, |checkbox| {
                        let toggle = move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                            view.update(cx, |this, cx| this.toggle(&id, cx)).ok();
                        };
                        checkbox.id("check-box").on_click(toggle).into_any_element()
                    })
                });
                painter
            };
            let mut tree = Tree::new(TreeLayout::from_theme(cx), cell, cx);
            tree.set_search_text(move |id| search_text(id).to_string());
            // `getToggleClickCount` -1.
            tree.set_double_click_any_row(true);
            tree.set_roots(roots, cx);
            tree
        });
        Self { tree, checks }
    }

    pub fn tree(&self) -> &Entity<Tree<T>> {
        &self.tree
    }

    pub fn is_checked(&self, id: &T) -> bool {
        self.checks.borrow().is_checked(id)
    }

    /// `CheckedTreeNode.setChecked`: this node alone.
    pub fn set_checked(&mut self, id: T, checked: bool, cx: &mut Context<Self>) {
        self.checks.borrow_mut().checked.insert(id, checked);
        self.changed(cx);
    }

    fn toggle(&mut self, id: &T, cx: &mut Context<Self>) {
        let checked = !self.is_checked(id);
        self.checks.borrow_mut().set(id, checked);
        self.changed(cx);
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.tree.update(cx, |_, cx| cx.notify());
        cx.notify();
    }
}

impl<T: TreeId> Render for CheckboxTree<T> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // `setupKeyListener`: Space, unless it is the speed search's.
        let toggle = cx.listener(|this, event: &KeyDownEvent, _, cx| {
            if event.keystroke.key != "space" || this.tree.read(cx).is_searching() {
                return;
            }
            if let Some(selected) = this.tree.read(cx).selected().cloned() {
                this.toggle(&selected, cx);
                cx.stop_propagation();
            }
        });
        div().size_full().on_key_down(toggle).child(self.tree.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_follow_the_policy() {
        let roots = vec![TreeNode::branch(0, vec![TreeNode::leaf(1), TreeNode::leaf(2)])];
        let policy = CheckPolicy { check_children: true, uncheck_children: true, check_parents: true, uncheck_parents: false };
        let mut checks = Checks { policy, roots: roots.clone(), checked: HashMap::new() };
        let status = |checks: &Checks<i32>| checks.status(&roots[0]);
        assert_eq!(status(&checks), Some(true));
        checks.set(&1, false);
        assert_eq!((checks.is_checked(&0), status(&checks)), (true, None));
        // The parent differs from children that agree.
        checks.set(&2, false);
        assert_eq!(status(&checks), None);
        checks.set(&0, false);
        assert_eq!(status(&checks), Some(false));
        checks.set(&2, true);
        assert_eq!((checks.is_checked(&0), checks.is_checked(&1), status(&checks)), (true, false, None));
        checks.set(&0, true);
        assert!(checks.is_checked(&1));
    }
}
