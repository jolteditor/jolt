// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/CheckboxTreeHelper.kt
// - platform/platform-api/src/com/intellij/ui/CheckboxTreeBase.kt

//! A tree whose rows have check boxes (`CheckboxTree`), a parent's showing whether its children agree.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement, Render, SharedString, StatefulInteractiveElement as _, Styled, Window, div, px,
};

use crate::checkbox::{ICON_SIZE, three_state_icon_path};
use crate::colored_text::{ColoredCell, Fragment};
use crate::tree::{Tree, TreeId, TreeLayout, TreeNode, TreeRow};
use crate::{ActiveTheme, icon};

/// The check box's width in a row (`ThreeStateCheckBox`).
pub const CHECKBOX_WIDTH: f32 = 24.;

/// A row's cell with its check box before it: checked, clear, or the third state for none. `listen` adds what the
/// box listens to, in all the room that it has in the row.
pub fn checkbox_cell(
    checked: Option<bool>,
    enabled: bool,
    cell: ColoredCell,
    row_height: f32,
    listen: impl FnOnce(Div) -> AnyElement,
) -> AnyElement {
    let checkbox_icon = three_state_icon_path(checked, enabled, false);
    let checkbox = div()
        .absolute()
        .top_0()
        .bottom_0()
        .left_0()
        .w(px(CHECKBOX_WIDTH))
        .child(div().absolute().left_0().top(px((row_height - ICON_SIZE) / 2.)).child(icon(checkbox_icon).size(px(ICON_SIZE))));
    div()
        .relative()
        .size_full()
        .child(listen(checkbox))
        .child(div().absolute().top_0().bottom_0().left(px(CHECKBOX_WIDTH)).right_0().child(cell))
        .into_any_element()
}

/// What checking a node does to those above and below it (`CheckPolicy`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CheckPolicy {
    pub check_children: bool,
    pub uncheck_children: bool,
    pub check_parents: bool,
    pub uncheck_parents: bool,
}

impl CheckPolicy {
    /// `CheckboxTreeHelper.DEFAULT_POLICY`.
    pub const DEFAULT: Self = Self { check_children: true, uncheck_children: true, check_parents: false, uncheck_parents: true };
}

/// Which nodes are checked (`CheckedTreeNode.isChecked`), as they are unless told otherwise.
struct Checks<T> {
    policy: CheckPolicy,
    roots: Vec<TreeNode<T>>,
    checked: HashMap<T, bool>,
    /// The nodes whose boxes the user can't change (`CheckedTreeNode.setEnabled`).
    disabled: HashSet<T>,
    /// A click anywhere on a row checks it (`CheckPolicy.checkByRowClick`).
    by_row: bool,
}

/// The boxes that a check changed, each with whether it is checked now (`CheckboxTreeListener.nodeStateChanged`).
pub struct NodesChanged<T>(pub Vec<(T, bool)>);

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

    /// `getNodeStatus`: none if the node and those in it differ. With the default policy a node is as those in it are,
    /// if they agree.
    fn status(&self, node: &TreeNode<T>) -> Option<bool> {
        let own = self.is_checked(&node.id);
        let Some((first, others)) = node.children.split_first() else { return Some(own) };
        let status = self.status(first)?;
        let agree = others.iter().all(|child| self.status(child) == Some(status));
        (agree && (status == own || self.policy == CheckPolicy::DEFAULT)).then_some(status)
    }

    /// `changeNodeState`.
    fn change(&mut self, id: &T, checked: bool, changed: &mut Vec<(T, bool)>) {
        if self.is_checked(id) != checked {
            self.checked.insert(id.clone(), checked);
            changed.push((id.clone(), checked));
        }
    }

    fn set_all(&mut self, nodes: &[TreeNode<T>], checked: bool, changed: &mut Vec<(T, bool)>) {
        for node in nodes {
            self.change(&node.id, checked, changed);
            self.set_all(&node.children, checked, changed);
        }
    }

    /// `setNodeState`: what it changed.
    fn set(&mut self, id: &T, checked: bool) -> Vec<(T, bool)> {
        let mut changed = Vec::new();
        let Some(path) = path_to(&self.roots, id) else { return changed };
        let above: Vec<T> = path[..path.len() - 1].iter().map(|node| node.id.clone()).collect();
        let children = path[path.len() - 1].children.clone();
        self.change(id, checked, &mut changed);
        let policy = self.policy;
        let (parents, below) =
            if checked { (policy.check_parents, policy.check_children) } else { (policy.uncheck_parents, policy.uncheck_children) };
        if parents {
            for parent in above.iter().rev() {
                self.change(parent, checked, &mut changed);
            }
        }
        if below {
            self.set_all(&children, checked, &mut changed);
        }
        changed
    }
}

type Fragments<T> = dyn Fn(&T, &crate::tree::CellState, &App) -> Vec<Fragment>;
type Icons<T> = dyn Fn(&T) -> Option<SharedString>;

/// `JTree`'s `visibleRowCount`, and half a row more.
const VISIBLE_ROWS: f32 = 20.;
const EXTRA_ROWS: f32 = 0.5;

/// `CheckboxTree`. It notifies when a box changes; the selection is the [`tree`](Self::tree)'s.
pub struct CheckboxTree<T: TreeId> {
    tree: Entity<Tree<T>>,
    fragments: Rc<Fragments<T>>,
    /// The icons before the texts, if any rows have one.
    icons: Rc<RefCell<Option<Box<Icons<T>>>>>,
    checks: Rc<RefCell<Checks<T>>>,
}

impl<T: TreeId> EventEmitter<NodesChanged<T>> for CheckboxTree<T> {}

impl<T: TreeId> gpui::Focusable for CheckboxTree<T> {
    fn focus_handle(&self, cx: &App) -> gpui::FocusHandle {
        self.tree.focus_handle(cx)
    }
}

/// The colour of a row's text (`UIUtil.getTreeForeground`), the selection's while selected.
pub fn foreground(state: &crate::tree::CellState, cx: &App) -> gpui::Hsla {
    use crate::current_theme::tree;
    let theme = cx.theme();
    if state.selected { tree::selection_foreground(theme, state.focused) } else { tree::foreground(theme) }
}

/// `ColoredTreeCellRenderer.append`: a fragment's own colour, which some themes leave out of a focused selection.
pub fn own_color(color: gpui::Hsla, state: &crate::tree::CellState, cx: &App) -> gpui::Hsla {
    let forced = state.selected && state.focused && cx.theme().bool("Component.forceFocusedSelectionForeground", false);
    if forced { foreground(state, cx) } else { color }
}

/// `JBColor.BLUE`, of a node that was changed.
pub fn changed_color(cx: &App) -> gpui::Hsla {
    gpui::rgb(if cx.theme().is_dark() { 0x589DF6 } else { 0x0000FF }).into()
}

/// A row's icon and text.
fn cell_of<T>(
    id: &T,
    state: &crate::tree::CellState,
    fragments: &Fragments<T>,
    icons: &RefCell<Option<Box<Icons<T>>>>,
    cx: &App,
) -> ColoredCell {
    let cell = ColoredCell::new(state.row_height);
    let icon = icons.borrow().as_ref().and_then(|icon| icon(id));
    let cell = if let Some(icon) = icon { cell.icon(icon) } else { cell };
    cell.append_all(fragments(id, state, cx))
}

/// The preferred width of a row's box and text.
fn renderer_width<T: TreeId>(
    row: &TreeRow<T>,
    row_height: f32,
    fragments: &Fragments<T>,
    icons: &RefCell<Option<Box<Icons<T>>>>,
    window: &Window,
    cx: &App,
) -> f32 {
    let state = crate::tree::CellState::measuring(row, row_height);
    CHECKBOX_WIDTH + cell_of(&row.id, &state, fragments, icons, cx).preferred_width(window, cx)
}

impl<T: TreeId> CheckboxTree<T> {
    /// A tree of `roots`, all of them checked, with the texts that `text` gives.
    pub fn new(roots: Vec<TreeNode<T>>, policy: CheckPolicy, text: impl Fn(&T) -> SharedString + 'static, cx: &mut Context<Self>) -> Self {
        let text = Rc::new(text);
        let search_text = text.clone();
        let fragments = move |id: &T, state: &crate::tree::CellState, cx: &App| vec![Fragment::new(text(id), foreground(state, cx))];
        Self::with_fragments(roots, policy, fragments, move |id| search_text(id).to_string(), cx)
    }

    /// A tree whose rows are made up of fragments (`customizeRenderer`), found by the texts of `search_text`.
    pub fn with_fragments(
        roots: Vec<TreeNode<T>>,
        policy: CheckPolicy,
        fragments: impl Fn(&T, &crate::tree::CellState, &App) -> Vec<Fragment> + 'static,
        search_text: impl Fn(&T) -> String + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let checks = Rc::new(RefCell::new(Checks {
            policy,
            roots: roots.clone(),
            checked: HashMap::new(),
            disabled: HashSet::new(),
            by_row: false,
        }));
        let (shown, view) = (checks.clone(), cx.weak_entity());
        let fragments: Rc<Fragments<T>> = Rc::new(fragments);
        let shown_fragments = fragments.clone();
        let icons: Rc<RefCell<Option<Box<Icons<T>>>>> = Rc::default();
        let shown_icons = icons.clone();
        let (measured_fragments, measured_icons) = (fragments.clone(), icons.clone());
        let tree = cx.new(|cx| {
            let cell = move |row: &crate::tree::TreeRow<T>, state: crate::tree::CellState, _: &mut Window, cx: &mut App| {
                let cell = cell_of(&row.id, &state, &*shown_fragments, &shown_icons, cx);
                let cell = crate::speed_search::highlight(cell, usize::MAX, state.speed_search.as_deref());
                let checks = shown.borrow();
                let status = path_to(&checks.roots, &row.id).and_then(|path| checks.status(path[path.len() - 1]));
                let (enabled, by_row) = (!checks.disabled.contains(&row.id), checks.by_row);
                let (view, id, row_height) = (view.clone(), row.id.clone(), state.row_height);
                let painter: crate::tree::CellPainter = Rc::new(move |window, cx| {
                    let (view, id) = (view.clone(), id.clone());
                    // `setupMouseListener`: the press selects the row, the click toggles its box and selects only its row, and isn't
                    // one that opens the row.
                    let toggle = move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
                        window.prevent_default();
                        view.update(cx, |this, cx| {
                            if this.tree.read(cx).is_enabled() && enabled {
                                this.toggle(&id, cx);
                                this.tree.update(cx, |tree, cx| tree.select_alone(id.clone(), cx));
                            }
                        })
                        .ok();
                    };
                    if by_row {
                        let width = CHECKBOX_WIDTH + cell.preferred_width(window, cx);
                        let area = div().id("check-box").absolute().top_0().bottom_0().left_0().w(px(width)).on_click(toggle);
                        let row = checkbox_cell(status, enabled, cell.clone(), row_height, IntoElement::into_any_element);
                        return div().relative().size_full().child(row).child(area).into_any_element();
                    }
                    checkbox_cell(status, enabled, cell.clone(), row_height, |checkbox| {
                        checkbox.id("check-box").on_click(toggle).into_any_element()
                    })
                });
                painter
            };
            let mut tree = Tree::new(TreeLayout::from_theme(cx), cell, cx);
            tree.set_search_text(search_text);
            tree.set_cell_width(move |row, window, cx| {
                renderer_width(row, TreeLayout::from_theme(cx).row_height, &*measured_fragments, &measured_icons, window, cx)
            });
            // `getToggleClickCount` -1.
            tree.set_double_click_any_row(true);
            tree.set_roots(roots, cx);
            tree
        });
        Self { tree, fragments, icons, checks }
    }

    /// Shows icons before the texts (`getTextRenderer().setIcon`).
    pub fn with_icons(self, icon: impl Fn(&T) -> Option<SharedString> + 'static) -> Self {
        self.icons.replace(Some(Box::new(icon)));
        self
    }

    /// `Tree.getPreferredSize` before the tree shows: the widest row's right end, and the rows, without the
    /// empty ones after them, which its viewport has no room for yet (`getAdditionalRowsHeight`).
    pub fn preferred_size(&self, window: &Window, cx: &App) -> gpui::Size<f32> {
        let tree = self.tree.read(cx);
        let layout = tree.layout();
        let widths = tree.rows().iter().map(|row| layout.renderer_x(row.depth) + self.renderer_width(row, window, cx));
        let rows = layout.row_height * tree.rows().len() as f32;
        gpui::size(widths.fold(0., f32::max) + layout.inset_right, layout.inset_top + rows + layout.inset_bottom)
    }

    fn renderer_width(&self, row: &TreeRow<T>, window: &Window, cx: &App) -> f32 {
        renderer_width(row, self.tree.read(cx).layout().row_height, &*self.fragments, &self.icons, window, cx)
    }

    /// Has a click anywhere on a row check it (`CheckPolicy.checkByRowClick`).
    pub fn check_by_row(self) -> Self {
        self.checks.borrow_mut().by_row = true;
        self
    }

    /// `CheckedTreeNode.setEnabled`: whether the user can change this node's box.
    pub fn set_node_enabled(&mut self, id: T, enabled: bool, cx: &mut Context<Self>) {
        let mut checks = self.checks.borrow_mut();
        let changed = if enabled { checks.disabled.remove(&id) } else { checks.disabled.insert(id) };
        drop(checks);
        if changed {
            self.changed(cx);
        }
    }

    /// `getPathBounds`: where a row's box and text are in the window.
    pub fn row_bounds(&self, id: &T, window: &Window, cx: &App) -> Option<gpui::Bounds<gpui::Pixels>> {
        let tree = self.tree.read(cx);
        let row = tree.rows().iter().find(|row| &row.id == id)?;
        tree.renderer_bounds(id, self.renderer_width(row, window, cx))
    }

    /// The preferred size of a scroll pane of it without a border before it is laid out
    /// (`JBViewport.getPreferredScrollableViewportSize`).
    pub fn pane_size(&self, window: &Window, cx: &App) -> gpui::Size<f32> {
        let layout = self.tree.read(cx).layout();
        let rows = layout.inset_top + layout.row_height * (VISIBLE_ROWS + EXTRA_ROWS) + layout.inset_bottom;
        gpui::size(self.preferred_size(window, cx).width + f32::from(crate::scrollbar::THICKNESS), rows)
    }

    /// `setEnabled`: a disabled tree looks the same.
    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.tree.update(cx, |tree, cx| tree.set_enabled(enabled, cx));
    }

    pub fn tree(&self) -> &Entity<Tree<T>> {
        &self.tree
    }

    /// Shows other nodes; those that are still there keep their boxes.
    pub fn set_roots(&mut self, roots: Vec<TreeNode<T>>, cx: &mut Context<Self>) {
        self.checks.borrow_mut().roots = roots.clone();
        self.tree.update(cx, |tree, cx| tree.set_roots(roots, cx));
        cx.notify();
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
        self.set_states([id], checked, cx);
    }

    fn set_states<'a>(&mut self, ids: impl IntoIterator<Item = &'a T>, checked: bool, cx: &mut Context<Self>) {
        for id in ids {
            let changed = self.checks.borrow_mut().set(id, checked);
            if !changed.is_empty() {
                cx.emit(NodesChanged(changed));
            }
        }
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
            let tree = this.tree.read(cx);
            let Some(lead) = tree.selected().filter(|lead| !this.checks.borrow().disabled.contains(lead)).cloned() else { return };
            // The others get the state that the lead takes.
            let selection: Vec<T> = tree.selection().into_iter().filter(|id| **id != lead).cloned().collect();
            let checked = !this.is_checked(&lead);
            this.set_states([&lead].into_iter().chain(&selection), checked, cx);
            cx.stop_propagation();
        });
        div().size_full().on_key_down(toggle).child(self.tree.clone())
    }
}

/// The popup of a tree was closed.
pub struct PopupClosed;

/// The size that the user gave a popup, for the next time that it shows.
pub type PopupSize = Rc<RefCell<Option<gpui::Size<gpui::Pixels>>>>;

/// A popup with a tree of check boxes in a scroll pane (`JBPopupFactory.createComponentPopupBuilder`).
pub struct CheckboxTreePopup<T: TreeId> {
    tree: Entity<CheckboxTree<T>>,
    mouse: Entity<crate::window_mouse::WindowMouse>,
    /// Kept if the popup can be resized (`setResizable`).
    size: Option<PopupSize>,
}

impl<T: TreeId> EventEmitter<PopupClosed> for CheckboxTreePopup<T> {}

impl<T: TreeId> gpui::Focusable for CheckboxTreePopup<T> {
    fn focus_handle(&self, cx: &App) -> gpui::FocusHandle {
        self.tree.read(cx).tree().focus_handle(cx)
    }
}

impl<T: TreeId> CheckboxTreePopup<T> {
    /// Opens it with its top left at `origin` on the screen, or where it fits near that; `content` is its size without its border.
    pub fn open(
        tree: Entity<CheckboxTree<T>>,
        origin: gpui::Point<gpui::Pixels>,
        content: gpui::Size<f32>,
        size: Option<PopupSize>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        use crate::popup_window;
        let border = popup_window::default_content_border(cx);
        let inset = 2. * popup_window::border_inset(border);
        let bounds = gpui::size(content.width + inset, content.height + inset);
        let origin = popup_window::fitted(popup_window::shown_at(origin, border), bounds, window, cx);
        let popup = crate::component_popup::ComponentPopup {
            bounds: gpui::Bounds::new(origin, bounds.map(px)),
            stays_when_inactive: false,
            dismissed: || PopupClosed,
            closes: |_| true,
        };
        let view = cx.new(|cx| Self { tree, mouse: cx.new(|_| Default::default()), size });
        crate::component_popup::show(view.clone(), popup, window, cx);
        view
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(PopupClosed);
    }
}

impl<T: TreeId> Render for CheckboxTreePopup<T> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(size) = &self.size {
            size.replace(Some(window.viewport_size()));
        }
        let theme = cx.theme();
        let border = crate::popup_window::default_content_border(cx);
        let content = div()
            .relative()
            .size_full()
            .bg(crate::current_theme::tree::background(theme))
            .font(crate::fonts::ui_font(&theme.ui_font_family))
            .text_size(theme.ui_font_size)
            .child(crate::scrollbar::pane_border(self.tree.clone(), window, cx))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && !this.tree.read(cx).tree().read(cx).is_searching() {
                    this.close(cx);
                    cx.stop_propagation();
                }
            }));
        let resizing = self.size.is_some().then(|| crate::window_mouse::resize_zones(&self.mouse, gpui::size(0., 0.)));
        crate::popup_window::bordered(border, content).relative().children(resizing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_follow_the_policy() {
        let roots = vec![TreeNode::branch(0, vec![TreeNode::leaf(1), TreeNode::leaf(2)])];
        let policy = CheckPolicy { check_children: true, uncheck_children: true, check_parents: true, uncheck_parents: false };
        let mut checks = Checks { policy, roots: roots.clone(), checked: HashMap::new(), disabled: HashSet::new(), by_row: false };
        let status = |checks: &Checks<i32>| checks.status(&roots[0]);
        assert_eq!(status(&checks), Some(true));
        checks.set(&1, false);
        assert_eq!((checks.is_checked(&0), status(&checks)), (true, None));
        assert_eq!(checks.set(&1, false), []);
        // The parent differs from children that agree.
        checks.set(&2, false);
        assert_eq!(status(&checks), None);
        assert_eq!(checks.set(&0, false), [(0, false)]);
        assert_eq!(status(&checks), Some(false));
        checks.set(&2, true);
        assert_eq!((checks.is_checked(&0), checks.is_checked(&1), status(&checks)), (true, false, None));
        checks.set(&0, true);
        assert!(checks.is_checked(&1));
        // Checking all children leaves their parent, which shows as they do.
        checks.policy = CheckPolicy::DEFAULT;
        checks.set(&0, false);
        checks.set(&1, true);
        assert_eq!(status(&checks), None);
        checks.set(&2, true);
        assert_eq!((checks.is_checked(&0), status(&checks)), (false, Some(true)));
    }

    /// What the reference's tree did.
    #[gpui::test]
    fn a_click_on_a_box_selects_its_row_alone(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (tree, mut cx) = cx.add_window_view(|_, cx| {
            let mut tree =
                CheckboxTree::new((0..5).map(TreeNode::leaf).collect(), CheckPolicy::DEFAULT, |row| format!("row {row}").into(), cx);
            tree.tree.update(cx, |tree, _| tree.set_multiple_selection(true));
            tree.set_node_enabled(3, false, cx);
            tree
        });
        let cx = &mut cx;
        cx.run_until_parked_with_frame();
        let doubles = Rc::new(std::cell::Cell::new(0));
        let count = doubles.clone();
        let inner = tree.read_with(cx, |tree, _| tree.tree.clone());
        let _events = cx.update(|_, cx| {
            cx.subscribe(&inner, move |_, event: &crate::tree::TreeEvent<i32>, _| {
                if matches!(event, crate::tree::TreeEvent::Activated(_)) {
                    count.set(count.get() + 1);
                }
            })
        });
        let (layout, depth) = inner.read_with(cx, |tree, _| (tree.layout(), tree.rows()[0].depth));
        let place =
            |row: i32, x: f32| gpui::point(px(layout.renderer_x(depth) + x), px(layout.inset_top + (row as f32 + 0.5) * layout.row_height));
        let click = |at: gpui::Point<gpui::Pixels>, click_count: usize, modifiers: gpui::Modifiers, cx: &mut gpui::VisualTestContext| {
            let button = gpui::MouseButton::Left;
            cx.simulate_event(gpui::MouseDownEvent { position: at, click_count, button, modifiers, first_mouse: false });
            cx.simulate_event(gpui::MouseUpEvent { position: at, click_count, button, modifiers });
        };
        let state = |cx: &gpui::VisualTestContext| {
            let checked = tree.read_with(cx, |tree, _| [0, 1, 2, 3].map(|row| tree.is_checked(&row)));
            (inner.read_with(cx, |tree, _| tree.selection().into_iter().copied().collect::<Vec<_>>()), checked, doubles.get())
        };
        let none = gpui::Modifiers::none();
        let (on_box, on_text) = (10., 40.);
        click(place(0, on_box), 1, none, cx);
        assert_eq!(state(cx), (vec![0], [false, true, true, true], 0));
        let toggle = cx.update(|_, cx| gpui::Modifiers::secondary_key(cx));
        click(place(2, on_box), 1, toggle, cx);
        assert_eq!(state(cx), (vec![2], [false, true, false, true], 0));
        click(place(3, on_box), 1, none, cx);
        assert_eq!(state(cx), (vec![3], [false, true, false, true], 0));
        (1..=2).for_each(|count| click(place(1, on_box), count, none, cx));
        assert_eq!(state(cx), (vec![1], [false, true, false, true], 0));
        (1..=2).for_each(|count| click(place(1, on_text), count, none, cx));
        assert_eq!(state(cx), (vec![1], [false, true, false, true], 1));
        (1..=2).for_each(|count| click(place(3, on_box), count, none, cx));
        assert_eq!(state(cx), (vec![3], [false, true, false, true], 1));
        // Anywhere on a row.
        tree.update(cx, |tree, cx| {
            tree.checks.borrow_mut().by_row = true;
            cx.notify();
        });
        click(place(0, on_text), 1, none, cx);
        assert_eq!(state(cx), (vec![0], [true, true, false, true], 1));
    }
}
