// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/ui.tree/src/com/intellij/ui/tree/ui/DefaultTreeUI.java (row and selection painting)
// - platform/ui.tree/src/com/intellij/ui/tree/ui/TreeAction.java
// - platform/ui.tree/src/com/intellij/ui/TreeActions.java
// - platform/ui.tree/src/com/intellij/ui/tree/ui/Control.java
// - platform/ui.tree/src/com/intellij/ui/tree/ui/ClassicPainter.java (control and renderer offsets)
// - platform/ui.tree/src/com/intellij/ui/tree/AsyncTreeModel.java (children that change places)
// - platform/ui.tree/src/com/intellij/ui/tree/RestoreSelectionListener.java
// - platform/platform-api/src/com/intellij/ui/treeStructure/Tree.java (selection on right click)
// - platform/platform-api/src/com/intellij/ui/AutoScrollToSourceHandler.kt
// - platform/platform-impl/src/com/intellij/ui/TreeSpeedSearch.java
// - platform/platform-impl/src/com/intellij/ui/SpeedSearchBase.java
// - platform/util/ui/src/com/intellij/ui/SmartExpander.java
// - platform/platform-api/src/com/intellij/util/ui/tree/TreeUtil.java
// - platform/platform-api/src/com/intellij/ide/DefaultTreeExpander.kt
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/HoverChangesTree.kt
// - platform/platform-impl/src/com/intellij/ui/stripe/TreeUpdater.java
// - platform/platform-impl/src/com/intellij/ui/stripe/Updater.java

//! A tree (`JTree` as IntelliJ's `Tree` sets it up): rows of nodes with their depth, an expand
//! control before the expandable ones, a selection, the keyboard, a scroll bar over it, and a
//! renderer the owner supplies for each row's cell.
//!
//! The owner keeps its own model and gives the tree its structure as [`TreeNode`]s of ids
//! ([`Tree::set_roots`]), rebuilding it when its model changes or when the tree expands a node
//! whose children it loads lazily. The tree keeps the expansion, the selection and the scroll
//! position, and reports what the user does as [`TreeEvent`]s.

mod dragging;
mod editing;
mod opening;

pub use dragging::{AtRow, DraggedOver, Dragging, FilesDrop, TreeDrop, takes_rows};

pub use editing::NodeEditor;

use std::collections::HashSet;
use std::hash::Hash;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyBinding,
    MouseButton, MouseDownEvent, ParentElement, Pixels, Point, Render, SharedString, StatefulInteractiveElement as _, Styled, Window,
    actions, canvas, div, point, px,
};

use crate::copied_rows::CopiesRows;
use crate::current_theme::tree;
use crate::error_stripe::{ErrorStripe, ErrorStripes};
use crate::gradient_viewport::GradientEdges;
use crate::icons::general;
use crate::list_selection::position_adjustment;
use crate::popup_menu::ActionTexts;
use crate::scrollbar::{self, Axis, ScrollRange, Scrollbar};
use crate::speed_search::{Comparator, SpeedSearch, SpeedSearchHost, SpeedSearchInput};
use crate::spinning_icon::BusyIcon;
use crate::uniform_list::{ScrollStrategy, UniformListScrollHandle, uniform_list};
use crate::{ActiveTheme, icon};

actions!(
    tree,
    [SelectPrevious, SelectNext, SelectFirst, SelectLast, SelectAll, ExpandSelected, CollapseSelected, ActivateSelected, PageUp, PageDown]
);

/// The key context of a focused tree, where the keymap's moves (`ACTIONS`) are bound too.
pub const KEY_CONTEXT: &str = "Tree";

/// The key context of a tree with marks in its scroll bar, where `ERROR_ACTIONS` are bound.
pub const ERROR_STRIPES_KEY_CONTEXT: &str = "ErrorStripes";

/// `getNextErrorShortcut` and `getPreviousErrorShortcut`.
pub const ERROR_ACTIONS: [&str; 2] = ["GotoNextError", "GotoPreviousError"];

/// `TreeActions`, by whose shortcuts the keymap moves a tree's selection. (Those `TreeAction` has no counterpart of, such
/// as `Tree-selectChildExtendSelection`, do nothing.)
pub const ACTIONS: [&str; 18] = [
    "Tree-selectFirst",
    "Tree-selectFirstExtendSelection",
    "Tree-selectLast",
    "Tree-selectLastExtendSelection",
    "Tree-selectPrevious",
    "Tree-selectPreviousExtendSelection",
    "Tree-selectNext",
    "Tree-selectNextExtendSelection",
    "Tree-selectParentNoCollapse",
    "Tree-selectParent",
    "Tree-selectChild",
    "Tree-scrollUpChangeSelection",
    "Tree-scrollUpExtendSelection",
    "Tree-scrollDownChangeSelection",
    "Tree-scrollDownExtendSelection",
    "Tree-selectNextSibling",
    "Tree-selectPreviousSibling",
    "Tree-startEditing",
];

/// The keys of every tree (Swing's `BasicTreeUI` input map: `selectPrevious`, `selectNext`,
/// `selectFirst`, `selectLast`, `selectChild`, `selectParent`; Enter as IntelliJ's trees use it).
pub fn bind_keys(cx: &mut App) {
    crate::speed_search::bind_keys(KEY_CONTEXT, cx);
    cx.bind_keys([
        KeyBinding::new("up", SelectPrevious, Some(KEY_CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(KEY_CONTEXT)),
        KeyBinding::new("home", SelectFirst, Some(KEY_CONTEXT)),
        KeyBinding::new("end", SelectLast, Some(KEY_CONTEXT)),
        KeyBinding::new("pageup", PageUp, Some(KEY_CONTEXT)),
        KeyBinding::new("pagedown", PageDown, Some(KEY_CONTEXT)),
        KeyBinding::new("right", ExpandSelected, Some(KEY_CONTEXT)),
        KeyBinding::new("left", CollapseSelected, Some(KEY_CONTEXT)),
        KeyBinding::new("enter", ActivateSelected, Some(KEY_CONTEXT)),
        KeyBinding::new("f2", crate::PerformAction { id: "Tree-startEditing".into() }, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-up", crate::PerformAction { id: "Tree-selectPreviousExtendSelection".into() }, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-down", crate::PerformAction { id: "Tree-selectNextExtendSelection".into() }, Some(KEY_CONTEXT)),
        // `Tree.ancestorInputMap`'s selectAll: Cmd+A in the Aqua look and feel, Ctrl+A elsewhere.
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-a", SelectAll, Some(KEY_CONTEXT)),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-a", SelectAll, Some(KEY_CONTEXT)),
    ]);
}

/// `Popup.separatorInsets`' sides: a separator row's line keeps 8 from the tree's sides.
const SEPARATOR_INSET: f32 = 8.;

/// `DefaultTreeUI.HORIZONTAL_SELECTION_OFFSET`.
pub const HORIZONTAL_SELECTION_OFFSET: f32 = 12.;
/// `ScrollingUtil.ROW_PADDING`: the rows kept in view around a selected path.
const ROW_PADDING: usize = 2;
/// The width of a row's control as `TreeUtil.internalScroll` has it.
const CONTROL_ROOM: f32 = 20.;

/// `JTree.getVisibleRowCount`'s default: the least number of rows that a tree's width goes by.
const VISIBLE_ROW_COUNT: usize = 20;

/// `ide.tree.preferable.right.margin`, in percent of the view's width.
const PREFERABLE_RIGHT_MARGIN: f32 = 25.;
/// How far the selection reaches past a long renderer's end (`DefaultTreeUI`'s `rendererRight`).
const RENDERER_SELECTION_GAP: f32 = 4.;
/// `ClassicPainter.GAP`: the least space between the expand control and the renderer.
const CLASSIC_PAINTER_GAP: i32 = 2;
/// The expand control's width: the New UI chevrons are 16 pixels.
pub const CONTROL_WIDTH: i32 = 16;

/// What a tree's ids need.
pub trait TreeId: Clone + Eq + Hash + 'static {}

impl<T: Clone + Eq + Hash + 'static> TreeId for T {}

/// A node of the tree's structure. A node that is not a leaf shows the expand control even with no
/// children yet (its children load when it expands).
#[derive(Clone, Debug)]
pub struct TreeNode<T> {
    pub id: T,
    pub leaf: bool,
    pub children: Vec<TreeNode<T>>,
}

/// A tree's nodes from top to bottom, collapsed ones too: each with whether it is a leaf, and where those in it end.
struct Leaves<T> {
    nodes: Vec<(T, bool, usize)>,
}

impl<T: TreeId> Leaves<T> {
    fn first(&self, range: std::ops::Range<usize>) -> Option<T> {
        self.nodes[range].iter().find(|(_, leaf, _)| *leaf).map(|(id, ..)| id.clone())
    }

    fn last(&self, range: std::ops::Range<usize>) -> Option<T> {
        self.nodes[range].iter().rfind(|(_, leaf, _)| *leaf).map(|(id, ..)| id.clone())
    }

    /// `findNextLeaf`: the first leaf in a node or else after it, upwards the last one in it or else before it.
    fn next(&self, from: &T, down: bool) -> Option<T> {
        let at = self.nodes.iter().position(|(id, ..)| id == from)?;
        let end = self.nodes[at].2;
        if down { self.first(at + 1..self.nodes.len()) } else { self.last(at + 1..end).or_else(|| self.last(0..at)) }
    }
}

impl<T> TreeNode<T> {
    pub fn leaf(id: T) -> Self {
        Self { id, leaf: true, children: Vec::new() }
    }

    pub fn branch(id: T, children: Vec<TreeNode<T>>) -> Self {
        Self { id, leaf: false, children }
    }
}

/// A visible row.
#[derive(Clone, Debug)]
pub struct TreeRow<T> {
    pub id: T,
    /// `TreeUtil.getNodeDepth` under a hidden root: the top nodes are 1, or 0 without root handles.
    pub depth: usize,
    pub leaf: bool,
    pub expanded: bool,
}

/// Where a row's parts go (`ClassicPainter` after the tree's insets): the tree's left inset and
/// its indents (`Tree.leftChildIndent`, `Tree.rightChildIndent`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TreeLayout {
    pub inset_left: f32,
    /// The right inset, which the tree's preferred width includes past its widest row.
    pub inset_right: f32,
    pub inset_top: f32,
    pub inset_bottom: f32,
    pub left_indent: i32,
    pub right_indent: i32,
    pub row_height: f32,
    /// The empty rows below the last (`Tree.getEffectiveAdditionalRowsCount`).
    pub additional_rows: usize,
    /// An empty row's height (`Tree.getDefaultRowHeight`): the tree's row height, or
    /// `Tree.rowHeight` when its rows take their renderer's height.
    pub default_row_height: f32,
}

/// `ide.tree.additional.rows.count`'s default: a tree keeps one empty row below its last, "to
/// improve readability and reduce clutter at the bottom of the tree".
pub const ADDITIONAL_ROWS: usize = 1;

impl TreeLayout {
    /// The theme's tree: `Tree.border`, the indents and `Tree.rowHeight`.
    pub fn from_theme(cx: &App) -> Self {
        let theme = cx.theme();
        let insets = tree::insets(theme);
        Self {
            inset_left: f32::from(insets.left),
            inset_right: f32::from(insets.right),
            inset_top: f32::from(insets.top),
            inset_bottom: f32::from(insets.bottom),
            left_indent: tree::left_child_indent(theme),
            right_indent: tree::right_child_indent(theme),
            row_height: f32::from(tree::row_height(theme)),
            additional_rows: ADDITIONAL_ROWS,
            default_row_height: f32::from(tree::row_height(theme)),
        }
    }

    /// The room the empty rows below the last take (`Tree.getAdditionalRowsHeight`): no more than
    /// the viewport less a row, so that a row always shows.
    pub fn additional_height(&self, viewport: f32) -> f32 {
        let extra = self.default_row_height * self.additional_rows as f32;
        extra.min((viewport - self.default_row_height).max(0.))
    }

    /// This layout after the theme changed from `old` to `new`: what it took from the theme is the new one's.
    fn updated(self, old: &Self, new: &Self) -> Self {
        let float = |own: f32, old: f32, new: f32| if own == old { new } else { own };
        let int = |own: i32, old: i32, new: i32| if own == old { new } else { own };
        let own_insets = (self.inset_left, self.inset_top, self.inset_bottom) != (old.inset_left, old.inset_top, old.inset_bottom);
        let inset = |own: f32, new: f32| if own_insets { own } else { new };
        Self {
            inset_left: inset(self.inset_left, new.inset_left),
            inset_right: inset(self.inset_right, new.inset_right),
            inset_top: inset(self.inset_top, new.inset_top),
            inset_bottom: inset(self.inset_bottom, new.inset_bottom),
            left_indent: int(self.left_indent, old.left_indent, new.left_indent),
            right_indent: int(self.right_indent, old.right_indent, new.right_indent),
            row_height: float(self.row_height, old.row_height, new.row_height),
            additional_rows: self.additional_rows,
            default_row_height: new.default_row_height,
        }
    }

    fn indents(&self) -> (i32, i32) {
        ((CONTROL_WIDTH / 2).max(self.left_indent), self.right_indent.max(0))
    }

    /// `getControlOffset`: the expand control's x for a node that is not a leaf, below the top
    /// nodes of a tree without root handles, which have none.
    pub fn control_x(&self, depth: usize) -> f32 {
        let (left, right) = self.indents();
        let levels = (depth as i32 - 1) * (left + right);
        self.inset_left + (levels + left - CONTROL_WIDTH / 2) as f32
    }

    /// `getRendererOffset`: the renderer's x.
    pub fn renderer_x(&self, depth: usize) -> f32 {
        if depth == 0 {
            return self.inset_left;
        }
        let (left, right) = self.indents();
        let levels = (depth as i32 - 1) * (left + right);
        let offset = (CONTROL_WIDTH + left - CONTROL_WIDTH / 2 + CLASSIC_PAINTER_GAP).max(left + right);
        self.inset_left + (levels + offset) as f32
    }
}

/// A node's arrow in its row, `height` high, for the row to give a press to (`Control.Painter`). Presses on it are those a
/// pixel above and below it too (`DefaultTreeUI.isLocationInExpandControl`).
pub(crate) fn expand_control<T>(index: usize, layout: &TreeLayout, row: &TreeRow<T>, height: f32) -> gpui::Stateful<gpui::Div> {
    let path = if row.expanded { general::CHEVRON_DOWN } else { general::CHEVRON_RIGHT };
    div()
        .id(("tree-control", index))
        .absolute()
        .left(px(layout.control_x(row.depth)))
        .top(px(((height as i32 - CONTROL_WIDTH) / 2 - 1) as f32))
        .w(px(CONTROL_WIDTH as f32))
        .h(px((CONTROL_WIDTH + 2) as f32))
        .pt(px(1.))
        .child(icon(path))
}

/// The rows a tree shows: its nodes in order, those under a collapsed one left out.
pub(crate) fn visible_rows<T: TreeId>(roots: &[TreeNode<T>], depth: usize, expanded: &HashSet<T>) -> Vec<TreeRow<T>> {
    fn walk<T: TreeId>(nodes: &[TreeNode<T>], depth: usize, expanded: &HashSet<T>, rows: &mut Vec<TreeRow<T>>) {
        for node in nodes {
            let open = !node.leaf && expanded.contains(&node.id);
            rows.push(TreeRow { id: node.id.clone(), depth, leaf: node.leaf, expanded: open });
            if open {
                walk(&node.children, depth + 1, expanded, rows);
            }
        }
    }
    let mut rows = Vec::new();
    walk(roots, depth, expanded, &mut rows);
    rows
}

/// The expanded nodes that show under a node, the last ones first: they collapse with it, if that is on (`Tree.collapsePath`).
pub(crate) fn expanded_under<T: TreeId>(node: &TreeNode<T>, expanded: &HashSet<T>) -> Vec<T> {
    if !crate::advanced_settings::COLLAPSE_RECURSIVELY.is_on() {
        return Vec::new();
    }
    let rows = visible_rows(&node.children, 1, expanded);
    rows.into_iter().rev().filter(|row| row.expanded).map(|row| row.id).collect()
}

/// Where Left goes from a row that isn't expanded (`TreeAction.selectParent` under a hidden root): its parent, or from a top
/// row the expanded one before it, else the first.
pub(crate) fn row_above<T>(rows: &[TreeRow<T>], index: usize) -> Option<usize> {
    let above = &rows[..index];
    let parent = above.iter().rposition(|row| row.depth + 1 == rows[index].depth);
    parent.or_else(|| (index > 0).then(|| above.iter().rposition(|row| row.expanded).unwrap_or(0)))
}

/// The header over a tree's rows: its height and what it shows, where there is one.
type TreeHeader<T> = Rc<dyn Fn(&Tree<T>, &mut Window, &mut App) -> Option<(f32, AnyElement)>>;
type RendererSize<T> = Rc<dyn Fn(&TreeRow<T>, f32, &Window, &App) -> gpui::Size<f32>>;
type MeasuredRenderers<T> = Rc<std::cell::RefCell<std::collections::HashMap<T, gpui::Size<f32>>>>;

/// The heights of rows that are as high as their renderers (`JTree.setRowHeight(0)`).
struct RowHeights<T> {
    renderer_size: RendererSize<T>,
    /// What they were measured at: the view's width and the font's size.
    measured_at: (f32, Pixels),
    measured: MeasuredRenderers<T>,
    /// Where each row ends from the first one's top.
    ends: Rc<[f32]>,
}

/// What a tree's rows say under the pointer, and where in a row it has to be.
struct RowTooltips<T> {
    text: Rc<dyn Fn(&T, &App) -> Option<SharedString>>,
    across: Rc<dyn Fn(&TreeRow<T>, &Window, &App) -> std::ops::Range<f32>>,
}

/// How the tree paints its rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeStyle {
    /// `DefaultTreeUI` in the New UI: the selection a rounded rectangle inside the tree's sides,
    /// the expand controls painted by the tree.
    Default,
    /// `WideSelectionTreeUI` (`SettingsTreeView.MyTreeUi`): the selection fills the row, and the
    /// renderer, which spans the row, paints everything else.
    Wide,
}

/// The state a renderer draws a row's cell for.
#[derive(Clone, Debug)]
pub struct CellState {
    pub index: usize,
    pub depth: usize,
    pub leaf: bool,
    pub expanded: bool,
    pub selected: bool,
    /// Whether the tree paints its selection as focused.
    pub focused: bool,
    /// Whether the row is the lead selection, the one the selection last moved to: with the
    /// focus, the one a renderer is told has it (`JTree.getTreeCellRendererComponent`'s `hasFocus`).
    pub lead: bool,
    /// The speed search's matcher while its popup shows, for the renderer to mark the matches in
    /// its main text (`ColoredTreeCellRenderer`: `SpeedSearchUtil.applySpeedSearchHighlightingFiltered`).
    pub speed_search: Option<Rc<crate::name_matcher::MinusculeMatcher>>,
    pub hovered: bool,
    pub row_height: f32,
    /// Where the cell starts in the row.
    pub x: f32,
}

impl CellState {
    /// The state to measure a row's cell in.
    pub fn measuring<T>(row: &TreeRow<T>, row_height: f32) -> Self {
        Self {
            index: 0,
            depth: row.depth,
            leaf: row.leaf,
            expanded: false,
            selected: false,
            focused: false,
            lead: false,
            speed_search: None,
            hovered: false,
            row_height,
            x: 0.,
        }
    }
}

/// A row's cell: the renderer reads what the cell shows and returns the painter that draws it, the
/// element filling the renderer's bounds, from its offset to the row's right end (the whole row in
/// the wide style). The painter must draw from what the renderer read, never reading an entity:
/// the expanded item hint paints it in a window of its own, and GPUI runs an entity's window
/// updates in the window that last drew it.
pub type Renderer<T> = dyn Fn(&TreeRow<T>, CellState, &mut Window, &mut App) -> CellPainter;

/// A button over the end of the row under the mouse, and of the lead selection (`HoverIcon`).
pub struct HoverIcon {
    pub icon: &'static str,
    pub tooltip: SharedString,
    /// The shortcut after the tooltip's text.
    pub shortcut: Option<SharedString>,
    pub action: Rc<dyn Fn(&mut Window, &mut App)>,
}

const HOVER_ICON_SIZE: f32 = 16.;

/// Draws a row's cell, as the renderer returns it.
pub type CellPainter = crate::expandable_items::ItemPainter;

/// A painter drawing `element` (an element of data, such as a `ColoredCell`), each time a copy.
pub fn paint_element<E: IntoElement + Clone + 'static>(element: E) -> CellPainter {
    Rc::new(move |_, _| element.clone().into_any_element())
}

/// A painter drawing `element` once, for a tree that shows no hint: the row's
/// draw takes it, and a second paint draws nothing.
pub fn paint_once(element: AnyElement) -> CellPainter {
    let element = std::cell::RefCell::new(Some(element));
    Rc::new(move |_, _| element.borrow_mut().take().unwrap_or_else(|| gpui::div().into_any_element()))
}

/// A painter drawing nothing.
pub fn paint_nothing() -> CellPainter {
    Rc::new(|_, _| gpui::div().into_any_element())
}

pub enum TreeEvent<T> {
    SelectionChanged(Option<T>),
    /// A leaf opened by a double click or Enter (`EditSourceOnDoubleClickHandler`,
    /// `EditSourceOnEnterKeyHandler`); a node that is not a leaf toggles instead.
    Activated(T),
    /// A node expanded or collapsed: an owner that loads children lazily rebuilds the roots.
    ExpansionChanged(T),
    /// A right click on a row, selected first, or on no row (`PopupHandler`).
    ContextMenu {
        id: Option<T>,
        position: Point<Pixels>,
    },
    /// A popup tree's leaf asked to open its next step with Right (`handleSelect(false)`); a click
    /// or Enter activates it (`handleSelect(true)`).
    Opened(T),
    /// Enter on a row the owner takes it for ([`Tree::set_enter_rows`]).
    Entered(T),
    /// A node's text edited in place ([`Tree::set_editable`], `CellEditorListener.editingStopped`).
    Edited {
        id: T,
        text: String,
    },
}

/// Whether a row is a separator, and the icon a row draws where its expand control would be.
type RowCheck<T> = dyn Fn(&T) -> bool;
type RowStripe<T> = dyn Fn(&T, bool, &App) -> Option<ErrorStripe>;
type ControlIcon<T> = dyn Fn(&T) -> Option<SharedString>;

/// UISettings.showTreeIndentGuides and compactTreeIndents.
#[derive(Default, Clone, Copy, PartialEq)]
pub struct TreeAppearance {
    pub guides: bool,
    pub compact: bool,
}
impl gpui::Global for TreeAppearance {}

pub struct Tree<T: TreeId> {
    appearance: TreeAppearance,
    roots: Vec<TreeNode<T>>,
    /// Which nodes are leaves for Up, Down, Home and End while those stop at leaves only.
    stops_at_leaves: Option<Rc<dyn Fn(&T) -> bool>>,
    rows: Vec<TreeRow<T>>,
    expanded: HashSet<T>,
    selected: Option<T>,
    /// With `DISCONTIGUOUS_TREE_SELECTION`, the other selected rows beside the lead, and the row
    /// a Shift click extends from.
    multiple: bool,
    also_selected: Vec<T>,
    /// How many of those were selected before the lead: all, but for a range from below or everything selected at once.
    before_lead: usize,
    anchor: Option<T>,
    hovered: Option<T>,
    /// The row that an open menu is for, where a right click doesn't select. It is painted as if hovered.
    menu_row: Option<T>,
    /// `setEnabled`: a disabled tree takes no mouse and no keys, and looks the same.
    enabled: bool,
    layout: TreeLayout,
    row_heights: Option<RowHeights<T>>,
    style: TreeStyle,
    /// `TreeHoverListener`: the hovered row is painted like a selection.
    hover_painting: bool,
    /// `RenderingUtil.ALWAYS_PAINT_SELECTION_AS_FOCUSED`: focused while the window is active.
    always_focused: bool,
    /// `SmartExpander`: the only child of an expanded node expands too, and a collapsed node's
    /// expanded children collapse.
    search_text: Option<Rc<dyn Fn(&T, &App) -> String>>,
    copied_text: Option<Rc<dyn Fn(&[T], &App) -> String>>,
    /// See [`Tree::set_best_match`].
    best_match: Option<Rc<dyn Fn(&[T]) -> usize>>,
    /// See [`Tree::set_search_expands`].
    search_expands: bool,
    /// See [`Tree::set_searched_from_field`].
    searched_from_field: bool,
    /// All nodes from the top down for a search that expands them (`treePathTraverser`), empty for one that doesn't.
    all_nodes: Vec<T>,
    /// See [`Tree::set_search_origin`].
    search_origin: Option<Point<Pixels>>,
    /// See [`Tree::set_click_opens`], and the row pressed.
    click_opens: bool,
    /// See [`Tree::show_opened`].
    opens: Option<opening::Opens<T>>,
    pressed: Option<usize>,
    click: crate::press::Click,
    /// The row that a click took out of the selection, which still leads (`getLeadSelectionPath`): the keys go on from it.
    deselected_lead: Option<T>,
    /// `TreeSpeedSearch`, whose matches the renderers mark.
    speed_search: SpeedSearch,
    /// The viewport's height at the last paint, to tell whether a row shows.
    view_height: f32,
    /// The row to bring to the middle once the view's height is known (`showRowCentered`).
    center_row: Option<usize>,
    /// How its edges fade, in the theme's colors.
    edges: Option<Rc<dyn Fn(&App) -> GradientEdges>>,
    header: Option<TreeHeader<T>>,
    /// How far down the header covers the rows.
    covered_top: f32,
    keeps_rows_around: bool,
    /// The row to scroll to once the rows are laid out, and whether to the middle (`TreeUtil.scrollToVisible`).
    /// The menu shows once that row is in view.
    menu_waits: bool,
    visible_row: Option<(usize, bool)>,
    /// Whether the last frame has scrolled to `visible_row` already.
    scrolled_again: bool,
    /// `isHorizontalAutoScrollingEnabled`.
    scrolls_sideways: bool,
    actionable: Option<Rc<RowCheck<T>>>,
    single_click_dirs: bool,
    /// `ChangesTree`: a double click on any row activates it, a folder's too, and toggles none
    /// (`getToggleClickCount` -1, `ChangesTreeHandlers`).
    double_click_any_row: bool,
    smart_expander: bool,
    restores_selection: bool,
    collapses_moved: bool,
    /// `JTree.getShowsRootHandles`.
    root_handles: bool,
    /// A row's own background, under the selection (`Tree.getFileColorFor`).
    row_background: Option<Rc<RowBackground<T>>>,
    /// A row's button (`HoverChangesTree`).
    hover_icon: Option<Rc<dyn Fn(&T, &App) -> Option<HoverIcon>>>,
    empty_text: Option<SharedString>,
    empty_lines: Option<crate::status_text::StatusLines>,
    /// Origin for popups shown at the selection.
    origin: Point<Pixels>,
    renderer: Rc<Renderer<T>>,
    focus_handle: FocusHandle,
    scroll_handle: UniformListScrollHandle,
    scrollbar: Entity<Scrollbar>,
    horizontal_scrollbar: Entity<Scrollbar>,
    /// The renderer's preferred width for a row, which makes the tree as wide as its widest row and
    /// scroll sideways when that is wider than the view (`BasicTreeUI.getPreferredSize`).
    cell_width: Option<Rc<CellWidth<T>>>,
    /// The icon that turns in the corner while there is more to come (`myBusyIcon`).
    busy_icon: BusyIcon,
    /// The rows' tooltips (`getToolTipText`).
    tooltips: Option<RowTooltips<T>>,
    /// The row the pointer is on, for its tooltip (`getPathForLocation`).
    pointed: Option<T>,
    /// The renderers end at the view's right edge however wide they would be, and the tree doesn't
    /// scroll sideways (`RenderingHelper` with `HORIZONTAL_SCROLLBAR_NEVER`); an expanded one is
    /// drawn in full.
    shrinks: bool,
    /// See [`Tree::shrinks_long_selection`].
    shrinks_selection: bool,
    /// Rows that Enter reports rather than toggles (an action registered on the tree with Enter).
    enter_rows: Option<Rc<RowCheck<T>>>,
    enter_for_dialog: bool,
    /// The widest row in view and the tree's width at the last render, and the scroll position and view they are for.
    widest: Option<(usize, f32)>,
    measured_view: (Point<Pixels>, gpui::Size<Pixels>),
    /// A popup's tree (`GitBranchesPopupBase`'s): the selection follows the mouse, one click
    /// expands or opens (`toggleClickCount` 1).
    dragging: Option<Rc<Dragging<T>>>,
    drag_over: dragging::DragOver<T>,
    /// The row pressed among several that are selected, which it alone will be once released without a drag
    /// (`DnDAwareTree.processMouseEvent`).
    pressed_among: Option<T>,
    popup: bool,
    /// Rows drawn as separators, which can't be selected (`createTreeSeparator`).
    separators: Option<Rc<RowCheck<T>>>,
    /// The mark of a row in the scroll bar, and the rows the bar has those of. See [`Tree::set_error_stripes`].
    error_stripes: Option<Rc<RowStripe<T>>>,
    striped_rows: Option<u64>,
    /// Icons drawn in rows' control slots (`Control.CUSTOM_CONTROL`).
    custom_controls: Option<Rc<ControlIcon<T>>>,
    /// `RenderingUtil.CUSTOM_SELECTION_BACKGROUND` set to the focused selection: painted so
    /// whatever has the focus.
    selection_always_focused: bool,
    /// The hint showing the rest of a row cut off at the view's edge (`TreeExpandableItemsHandler`),
    /// keyed by the row, and the view's right edge.
    expandable: crate::expandable_items::ExpandableItemsHandler<T>,
    expandable_enabled: bool,
    view_right: Option<Pixels>,
    /// What the hint's listeners last saw: the selection's lead and size, the rows (counted by
    /// `rows_generation`) and whether the tree had the focus.
    expandable_seen: (Option<T>, usize, u64),
    rows_generation: u64,
    /// See [`Tree::set_editable`], and the node being edited.
    edited_text: Option<editing::EditedText<T>>,
    make_editor: Option<editing::MakeEditor<T>>,
    editing_icon: Option<editing::EditingIcon<T>>,
    editing: Option<editing::Editing<T>>,
    keeps_interrupted: bool,
}

type RowBackground<T> = dyn Fn(&T, &App) -> Option<gpui::Hsla>;
type CellWidth<T> = dyn Fn(&TreeRow<T>, &Window, &App) -> f32;

impl<T: TreeId> EventEmitter<TreeEvent<T>> for Tree<T> {}

/// AutoScrollToSourceHandler distinguishes an explicit click from keyboard
/// navigation. Programmatic selections and context clicks do neither.
pub struct AutoScrollToSource<T> {
    pub id: T,
    pub clicked: bool,
}
impl<T: TreeId> EventEmitter<AutoScrollToSource<T>> for Tree<T> {}

/// `ide.autoscroll.to.source.delay`.
const AUTO_SCROLL_DELAY: std::time::Duration = std::time::Duration::from_millis(100);

/// `AutoScrollToSourceHandler.install`: while `is_on`, a click on a row shows its source at once, and a row
/// selected otherwise does so after a delay, if the tree still has the focus.
pub fn auto_scroll_to_source<V: 'static, T: TreeId>(
    tree: &Entity<Tree<T>>,
    is_on: impl Fn(&V, &App) -> bool + 'static,
    scroll: impl Fn(&mut V, &T, &mut Context<V>) + 'static,
    window: &Window,
    cx: &mut Context<V>,
) {
    let mut waiting: Option<gpui::Task<()>> = None;
    let scroll = std::rc::Rc::new(scroll);
    cx.subscribe_in(tree, window, move |this, tree, request: &AutoScrollToSource<T>, window, cx| {
        drop(waiting.take());
        if !is_on(this, cx) {
            return;
        }
        if request.clicked {
            return scroll(this, &request.id, cx);
        }
        let (id, tree, scroll) = (request.id.clone(), tree.clone(), scroll.clone());
        waiting = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(AUTO_SCROLL_DELAY).await;
            this.update_in(cx, |this, window, cx| {
                if tree.read(cx).selected() == Some(&id) && tree.read(cx).is_focused(window) {
                    scroll(this, &id, cx);
                }
            })
            .ok();
        }));
    })
    .detach();
}

impl<T: TreeId> Focusable for Tree<T> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl<T: TreeId> Tree<T> {
    pub fn new(
        layout: TreeLayout,
        renderer: impl Fn(&TreeRow<T>, CellState, &mut Window, &mut App) -> CellPainter + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let scroll_handle = UniformListScrollHandle::new();
        let scrollbar = {
            let handle = scroll_handle.clone();
            let this = cx.weak_entity();
            cx.new(move |_| {
                Scrollbar::new(Axis::Vertical, false, move |offset, _, cx| {
                    let base = handle.0.borrow().base_handle.clone();
                    let current = base.offset();
                    base.set_offset(gpui::point(current.x, -offset));
                    this.update(cx, |_, cx| cx.notify()).ok();
                })
            })
        };
        let horizontal_scrollbar = {
            let handle = scroll_handle.clone();
            let this = cx.weak_entity();
            cx.new(move |_| {
                Scrollbar::new(Axis::Horizontal, false, move |offset, _, cx| {
                    let base = handle.0.borrow().base_handle.clone();
                    let current = base.offset();
                    base.set_offset(gpui::point(-offset, current.y));
                    this.update(cx, |_, cx| cx.notify()).ok();
                })
            })
        };
        // A tree's delegate reads the theme again when it changes (compact mode has lower rows).
        let mut themed = TreeLayout::from_theme(cx);
        cx.observe_global::<crate::Theme>(move |this: &mut Self, cx| {
            let new = TreeLayout::from_theme(cx);
            if new != themed {
                let layout = this.layout.updated(&themed, &new);
                themed = new;
                this.set_layout(layout, cx);
            }
        })
        .detach();
        Self {
            appearance: TreeAppearance::default(),
            roots: Vec::new(),
            stops_at_leaves: None,
            rows: Vec::new(),
            expanded: HashSet::new(),
            selected: None,
            multiple: false,
            also_selected: Vec::new(),
            before_lead: 0,
            anchor: None,
            hovered: None,
            menu_row: None,
            enabled: true,
            layout,
            style: TreeStyle::Default,
            hover_painting: false,
            always_focused: false,
            search_text: None,
            copied_text: None,
            best_match: None,
            search_expands: false,
            searched_from_field: false,
            all_nodes: Vec::new(),
            search_origin: None,
            click_opens: false,
            opens: None,
            pressed: None,
            click: Default::default(),
            deselected_lead: None,
            speed_search: SpeedSearch::new(Comparator::TREE),
            view_height: 0.,
            center_row: None,
            edges: None,
            header: None,
            covered_top: 0.,
            keeps_rows_around: false,
            visible_row: None,
            menu_waits: false,
            scrolled_again: false,
            scrolls_sideways: true,
            actionable: None,
            single_click_dirs: false,
            double_click_any_row: false,
            smart_expander: false,
            restores_selection: false,
            collapses_moved: false,
            root_handles: true,
            row_heights: None,
            row_background: None,
            hover_icon: None,
            empty_text: None,
            empty_lines: None,
            origin: Point::default(),
            renderer: Rc::new(renderer),
            focus_handle: cx.focus_handle().tab_stop(true),
            scroll_handle,
            scrollbar,
            horizontal_scrollbar,
            cell_width: None,
            busy_icon: BusyIcon::default(),
            tooltips: None,
            pointed: None,
            expandable: Default::default(),
            expandable_enabled: true,
            view_right: None,
            expandable_seen: (None, 0, 0),
            rows_generation: 0,
            error_stripes: None,
            striped_rows: None,
            shrinks: false,
            shrinks_selection: false,
            enter_rows: None,
            enter_for_dialog: false,
            widest: None,
            measured_view: Default::default(),
            dragging: None,
            drag_over: Default::default(),
            pressed_among: None,
            popup: false,
            separators: None,
            custom_controls: None,
            selection_always_focused: false,
            edited_text: None,
            editing: None,
            keeps_interrupted: false,
            make_editor: None,
            editing_icon: None,
        }
    }

    /// Whether the rows are scrolled away from the top (`SimpleToolWindowPanel.SCROLLED_STATE`).
    pub fn is_scrolled(&self) -> bool {
        self.scroll_handle.0.borrow().base_handle.offset().y < gpui::px(0.)
    }

    /// Lets the tree be as wide as its widest row, `width` giving a row's renderer width, and scroll
    /// sideways when the view is narrower.
    pub fn set_cell_width(&mut self, width: impl Fn(&TreeRow<T>, &Window, &App) -> f32 + 'static) {
        self.cell_width = Some(Rc::new(width));
    }

    /// Shows that the tree's nodes are being worked out (`Tree.setPaintBusy`, for one that `shouldShowBusyIconIfNeeded`).
    pub fn set_busy(&mut self, busy: bool, cx: &mut Context<Self>) {
        if self.busy_icon.set(busy, cx) {
            cx.notify();
        }
    }

    /// Where the renderer of a row at `depth` starts: in the wide style at the tree's edge, as it indents its content itself.
    fn renderer_x(&self, depth: usize) -> f32 {
        match self.style {
            TreeStyle::Default => self.layout().renderer_x(depth),
            TreeStyle::Wide => 0.,
        }
    }

    /// Gives the rows tooltips (`getToolTipText`), which are HTML. They show over the renderer, `across` saying where that is
    /// in a row.
    pub fn set_tooltips(
        &mut self,
        text: impl Fn(&T, &App) -> Option<SharedString> + 'static,
        across: impl Fn(&TreeRow<T>, &Window, &App) -> std::ops::Range<f32> + 'static,
    ) {
        self.tooltips = Some(RowTooltips { text: Rc::new(text), across: Rc::new(across) });
    }

    /// `JTree.getPathForLocation`, for a tree with tooltips.
    fn row_at_location(&self, at: Point<Pixels>, window: &Window, cx: &App) -> Option<&TreeRow<T>> {
        let layout = self.layout();
        let at = (at - self.origin - self.scroll_handle.0.borrow().base_handle.offset()).map(f32::from);
        let row = self.rows.get(self.row_at(at.y)).filter(|_| at.y >= layout.inset_top)?;
        (self.tooltips.as_ref()?.across)(row, window, cx).contains(&at.x).then_some(row)
    }

    /// The tooltip of the row under the pointer, which the tree has to find first: it takes the mouse's moves before the tooltip.
    fn row_tooltip(&self, cx: &mut Context<Self>) -> Option<crate::help_tooltip::HelpTooltip> {
        let text = self.tooltips.as_ref()?.text.clone();
        let tree = cx.weak_entity();
        Some(crate::help_tooltip::HelpTooltip::by_place(move |_, cx| text(tree.upgrade()?.read(cx).pointed.as_ref()?, cx)))
    }

    /// Has only the mouse show the rest of cut-off rows, not the selection (`ExpandableItemsHandler.IGNORE_ITEM_SELECTION`).
    pub fn hints_ignore_selection(&mut self) {
        self.expandable.ignore_selection();
    }

    /// Shrinks long renderers to the view, for a tree in a scroll pane without a horizontal bar;
    /// `width` gives a row's renderer width, for its hint.
    pub fn set_shrinking_rows(&mut self, width: impl Fn(&TreeRow<T>, &Window, &App) -> f32 + 'static) {
        self.set_cell_width(width);
        self.shrinks = true;
    }

    /// Whether the selection of a row longer than the view keeps its distance from the view's edge, rather than reaching past
    /// the row's end (`RenderingHelper.SHRINK_LONG_SELECTION`).
    pub fn shrinks_long_selection(mut self, on: bool) -> Self {
        self.shrinks_selection = on;
        self
    }

    /// While the tree scrolls sideways, the visible part of it: where it starts in the rows and how
    /// wide it is (`RenderingHelper`'s view bounds).
    fn view_bounds(&self) -> Option<(f32, f32)> {
        let (_, content) = self.widest?;
        let handle = self.scroll_handle.0.borrow();
        let view_width = f32::from(handle.last_item_size?.item.width);
        (content > view_width).then(|| (-f32::from(handle.base_handle.offset().x), view_width))
    }

    /// The widest row in view and the tree's width (`DefaultTreeUI.updateCachedPreferredSize`): the rows from the first in
    /// view on count, as many as the view shows but at least `JTree.getVisibleRowCount`, so the width changes with scrolling.
    fn widest_row(&self, window: &Window, cx: &App) -> Option<(usize, f32)> {
        if self.shrinks {
            return None;
        }
        let width = self.cell_width.as_ref()?;
        let layout = self.layout();
        let (offset, view) = self.view();
        let (view_width, view_height) = if view.width > px(0.) && view.height > px(0.) {
            (f32::from(view.width), f32::from(view.height))
        } else {
            let rows = layout.row_height * VISIBLE_ROW_COUNT as f32;
            (1. + layout.inset_left + layout.inset_right, rows + layout.inset_top + layout.inset_bottom)
        };
        let (left, top) = (-f32::from(offset.x), -f32::from(offset.y));
        let first = self.row_at(top).min(self.rows.len().checked_sub(1)?);
        let end = self.rows_above(top + view_height).max(first + VISIBLE_ROW_COUNT);
        let (widest, content) = self.rows[first..end.min(self.rows.len())]
            .iter()
            .enumerate()
            .map(|(index, row)| {
                let width = match &self.editing {
                    Some(editing) if editing.id == row.id => editing.size.width,
                    _ => width(row, window, cx),
                };
                // The rows' right edges (their renderer's x counts the left inset) and the right inset.
                let start = match self.style {
                    TreeStyle::Default => layout.renderer_x(row.depth),
                    TreeStyle::Wide => layout.inset_left,
                };
                (first + index, start + width + layout.inset_right)
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))?;
        // `ide.tree.prefer.to.shrink.width.on.scroll`: scrolled past the rows' ends, the view goes back to a margin after
        // them, or all the way when they fit (`ide.tree.prefer.aggressive.scrolling.to.the.left`).
        let right = left + view_width;
        let margin = if view_width < content { (view_width * PREFERABLE_RIGHT_MARGIN / 100.).floor() } else { 0. };
        Some((widest, if content < right { (content + margin).min(right) } else { content }))
    }

    /// How large the tree is with `rows` rows in view, for a popup that holds it (`getPreferredScrollableViewportSize`).
    pub fn preferred_size(&self, rows: usize, window: &Window, cx: &App) -> gpui::Size<f32> {
        let layout = self.layout();
        let width = self.cell_width.as_ref();
        let right = |row: &TreeRow<T>| layout.renderer_x(row.depth) + width.map_or(0., |width| width(row, window, cx)) + layout.inset_right;
        let widest = self.rows.iter().map(right).fold(0., f32::max);
        gpui::size(widest.ceil(), layout.inset_top + rows as f32 * layout.row_height + layout.inset_bottom)
    }

    /// The preferred height of a scroll pane of it without a border before it is laid out
    /// (`JBViewport.getPreferredScrollableViewportSize`): as many rows as `JTree`'s `visibleRowCount`, and half a row more
    /// where it has another number of them.
    pub fn pane_height(&self) -> f32 {
        const VISIBLE_ROWS: usize = 20;
        let layout = self.layout();
        let extra = if self.rows.len() == VISIBLE_ROWS { 0. } else { (layout.row_height / 2.).floor() };
        layout.inset_top + layout.row_height * VISIBLE_ROWS as f32 + extra + layout.inset_bottom
    }

    /// Where the rows are scrolled to and the size of the viewport, the tree's insets included, as last laid out.
    fn view(&self) -> (Point<Pixels>, gpui::Size<Pixels>) {
        let base = &self.scroll_handle.0.borrow().base_handle;
        (base.offset(), base.bounds().size)
    }

    /// Whether a scroll bar's thumb is being dragged (`JScrollBar.getValueIsAdjusting`), during which the width stays.
    fn is_adjusting(&self, cx: &App) -> bool {
        self.scrollbar.read(cx).is_adjusting() || self.horizontal_scrollbar.read(cx).is_adjusting()
    }

    /// `HoverChangesTree.install`: a button at the end of the rows for which there is one.
    pub fn set_hover_icon(&mut self, icon: impl Fn(&T, &App) -> Option<HoverIcon> + 'static) {
        self.hover_icon = Some(Rc::new(icon));
    }

    /// `HoverChangesTree.getComponentWidth`: the button's room at the visible part's right end, under a scroll bar that lies over
    /// the rows too.
    fn hover_icon_width(&self, cx: &App) -> f32 {
        let bar = self.scrollbar.read(cx);
        let range = bar.range().get();
        let lies_over = range.content > range.viewport && !bar.takes_space(cx);
        HOVER_ICON_SIZE + if lies_over { crate::scrollbar::LAF_WIDTH } else { 2. }
    }

    /// `HoverChangesTreeRenderer.prepareIcon`: none on the row whose hint shows.
    fn render_hover_icon(&self, row: &TreeRow<T>, state: &CellState, background: gpui::Hsla, cx: &App) -> Option<AnyElement> {
        if self.expandable.expanded() == Some(&row.id) || !(state.hovered || state.selected && state.lead) {
            return None;
        }
        let HoverIcon { icon: path, tooltip, shortcut, action } = self.hover_icon.as_ref()?(&row.id, cx)?;
        let theme = cx.theme();
        let hover_background = crate::current_theme::action_button::hover_background(theme);
        let width = self.hover_icon_width(cx);
        let button = div()
            .id(("tree-hover-icon", state.index))
            .group("tree-hover-icon")
            .absolute()
            .top_0()
            .bottom_0()
            .map(|button| match self.view_bounds() {
                Some((x, view_width)) => button.left(px(x + view_width - width)),
                None => button.right_0(),
            })
            .w(px(width))
            .bg(background)
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(((state.row_height - HOVER_ICON_SIZE) / 2.).floor()))
                    .size(px(HOVER_ICON_SIZE))
                    // `ColorIcon`'s arc of 4 is a diameter.
                    .rounded(px(2.))
                    .group_hover("tree-hover-icon", move |style| style.bg(hover_background))
                    .child(icon(path)),
            )
            .on_click(move |_, window, cx| action(window, cx));
        let tooltip = crate::help_tooltip::HelpTooltip::by_place(move |_, _| Some(tooltip.clone())).shortcut(shortcut);
        Some(tooltip.wrap(button, ("tree-hover-icon-tooltip", state.index)).into_any_element())
    }

    /// `Tree.setFileColorsEnabled`: colors for whole rows, under the selection.
    pub fn set_row_background(&mut self, background: impl Fn(&T, &App) -> Option<gpui::Hsla> + 'static) {
        self.row_background = Some(Rc::new(background));
    }

    /// `TreeUpdater`: marks in the scroll bar for the rows that `stripe` gives one, asked with whether the row is
    /// expanded. A click on a mark selects its row, as the shortcuts of `ERROR_ACTIONS` do with the next or previous one.
    /// When the marks change without the rows, [`Tree::error_stripes_changed`] asks again.
    pub fn set_error_stripes(&mut self, stripe: impl Fn(&T, bool, &App) -> Option<ErrorStripe> + 'static, cx: &mut Context<Self>) {
        self.error_stripes = Some(Rc::new(stripe));
        self.error_stripes_changed(cx);
    }

    pub fn error_stripes_changed(&mut self, cx: &mut Context<Self>) {
        self.striped_rows = None;
        cx.notify();
    }

    fn row_stripes(&self, cx: &App) -> Option<ErrorStripes> {
        let stripe = self.error_stripes.clone()?;
        let mut stripes = ErrorStripes::new(self.rows.len());
        for (index, row) in self.rows.iter().enumerate() {
            if let Some(stripe) = stripe(&row.id, row.expanded, cx) {
                stripes.add(index, stripe);
            }
        }
        Some(stripes)
    }

    fn update_error_stripes(&mut self, cx: &mut Context<Self>) {
        if self.striped_rows == Some(self.rows_generation) {
            return;
        }
        let Some(stripes) = self.row_stripes(cx) else { return };
        self.striped_rows = Some(self.rows_generation);
        let this = cx.weak_entity();
        let select = Rc::new(move |index, _: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| this.select_row(index, cx)).ok();
        });
        self.scrollbar.update(cx, |bar, cx| bar.set_error_stripes(stripes, select, cx));
    }

    /// `TreeUtil.selectRow`.
    fn select_row(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.get(index) {
            self.select_visible_path(row.id.clone(), cx);
        }
    }

    /// `Updater.selectNext` from the lowest selected row, or `selectPrevious` from the highest.
    fn select_error_stripe(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(stripes) = self.row_stripes(cx) else { return cx.propagate() };
        let mut selected = (0..self.rows.len()).filter(|&index| self.is_selected(&self.rows[index].id));
        let index = if forward { stripes.next(selected.next_back()) } else { stripes.previous(selected.next()) };
        if let Some(index) = index {
            self.select_row(index, cx);
        }
    }

    /// Replaces the renderer, as an owner does once it can hand the renderer itself.
    pub fn set_renderer(
        &mut self,
        renderer: impl Fn(&TreeRow<T>, CellState, &mut Window, &mut App) -> CellPainter + 'static,
        cx: &mut Context<Self>,
    ) {
        self.renderer = Rc::new(renderer);
        cx.notify();
    }

    pub fn style(mut self, style: TreeStyle) -> Self {
        self.style = style;
        self
    }

    /// Whether the tree scrolls sideways to a row it goes to (`setHorizontalAutoScrollingEnabled`).
    pub fn scrolls_sideways(mut self, on: bool) -> Self {
        self.scrolls_sideways = on;
        self
    }

    /// Whether the mouse over a row that is cut off shows the rest of it (`setExpandableItemsEnabled`).
    pub fn expandable_items(mut self, on: bool) -> Self {
        self.expandable_enabled = on;
        self
    }

    /// A popup's tree, see [`Tree::popup`].
    pub fn popup(mut self, on: bool) -> Self {
        self.popup = on;
        self
    }

    /// The selection painted as focused whatever has the focus.
    pub fn selection_always_focused(mut self, on: bool) -> Self {
        self.selection_always_focused = on;
        self
    }

    /// The selected row's top in the window (`getPathBounds`), where a popup's next step shows.
    pub fn selected_row_top(&self) -> Option<Pixels> {
        let index = self.selected_index()?;
        let scroll = f32::from(self.scroll_handle.0.borrow().base_handle.offset().y);
        Some(self.origin.y + px(self.row_place(index).0 + scroll))
    }

    /// `getPathBounds`: where a row's renderer, `width` wide, is in the window.
    pub fn renderer_bounds(&self, id: &T, width: f32) -> Option<gpui::Bounds<Pixels>> {
        let index = self.rows.iter().position(|row| &row.id == id)?;
        let scroll = self.scroll_handle.0.borrow().base_handle.offset();
        let (top, height) = self.row_place(index);
        let origin = self.origin + scroll + point(px(self.layout.renderer_x(self.rows[index].depth)), px(top));
        Some(gpui::Bounds::new(origin, gpui::size(px(width), px(height))))
    }

    /// `JTree.setRowHeight(0)`: rows as high as their renderers. `size` gives a renderer's size for its row and the width there is
    /// for it in the view. It is asked once for each row, until the width changes, the nodes are set again or
    /// [`Self::measure_rows_again`].
    pub fn set_renderer_size(&mut self, size: impl Fn(&TreeRow<T>, f32, &Window, &App) -> gpui::Size<f32> + 'static) {
        let measured = MeasuredRenderers::<T>::default();
        self.set_cell_width({
            let measured = measured.clone();
            move |row, _, _| measured.borrow().get(&row.id).map_or(0., |size| size.width)
        });
        self.row_heights = Some(RowHeights { renderer_size: Rc::new(size), measured_at: Default::default(), measured, ends: Rc::from([]) });
    }

    /// For rows of their own heights whose cells have changed (`TreeUtil.invalidateCacheAndRepaint`).
    pub fn measure_rows_again(&mut self, cx: &mut Context<Self>) {
        if let Some(heights) = &self.row_heights {
            heights.measured.borrow_mut().clear();
            cx.notify();
        }
    }

    /// Measures the rows that have heights of their own and haven't been in a view this wide.
    fn measure_rows(&mut self, view_width: f32, window: &Window, cx: &App) {
        let Some(heights) = &mut self.row_heights else { return };
        let measured_at = (view_width, cx.theme().ui_font_size);
        let mut measured = heights.measured.borrow_mut();
        if heights.measured_at != measured_at {
            heights.measured_at = measured_at;
            measured.clear();
        }
        // `MultilineTreeCellRenderer.getAvailableWidth`: a node's level counts the root, whether it shows or not.
        let layout = &self.layout;
        let (sides, indent) = (layout.inset_left + layout.inset_right, (layout.left_indent + layout.right_indent) as f32);
        let depth_of_top_nodes = usize::from(self.root_handles);
        for row in &self.rows {
            if !measured.contains_key(&row.id) {
                let level = row.depth + 1 - depth_of_top_nodes;
                let available = view_width - (sides + indent * level as f32) - 2.;
                measured.insert(row.id.clone(), (heights.renderer_size)(row, available, window, cx));
            }
        }
        drop(measured);
        self.place_rows();
    }

    /// Where the rows end that have heights of their own, one that hasn't been measured with the usual one.
    fn place_rows(&mut self) {
        let Some(heights) = &mut self.row_heights else { return };
        let measured = heights.measured.borrow();
        let mut end = 0.;
        let ends = self.rows.iter().map(|row| {
            // `BasicTreeUI.NodeDimensionsHandler`: the row that is edited is as high as its editor.
            let edited = self.editing.as_ref().filter(|editing| editing.id == row.id).map(|editing| editing.size);
            end += edited.or(measured.get(&row.id).copied()).map_or(self.layout.row_height, |size| size.height);
            end
        });
        heights.ends = ends.collect();
    }

    /// `JTree.getRowBounds`: a row's top in the tree, its inset included, and its height.
    fn row_place(&self, index: usize) -> (f32, f32) {
        let height = self.layout.row_height;
        let (top, height) = match &self.row_heights {
            Some(heights) => {
                let end = |index: usize| heights.ends.get(index).copied();
                let top = index.checked_sub(1).and_then(end).unwrap_or(0.);
                (top, end(index).map_or(height, |end| end - top))
            }
            None => (index as f32 * height, height),
        };
        (self.layout.inset_top + top, height)
    }

    /// The row at `y` in the tree, the first one above the rows, and one after the last below them.
    fn row_at(&self, y: f32) -> usize {
        let y = y - self.layout.inset_top;
        match &self.row_heights {
            Some(heights) => heights.ends.partition_point(|&end| end <= y),
            None => (y / self.layout.row_height).floor().max(0.) as usize,
        }
    }

    /// How many rows start above `y` in the tree.
    fn rows_above(&self, y: f32) -> usize {
        let y = y - self.layout.inset_top;
        match &self.row_heights {
            Some(heights) if y > 0. => heights.ends.partition_point(|&end| end < y) + 1,
            Some(_) => 0,
            None => (y / self.layout.row_height).ceil().max(0.) as usize,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.enabled = enabled;
        cx.notify();
    }

    /// Rows `separator` picks are separators.
    pub fn set_separators(&mut self, separator: impl Fn(&T) -> bool + 'static) {
        self.separators = Some(Rc::new(separator));
    }

    /// Rows draw the icon `control` gives in their control slot, leaves too.
    pub fn set_custom_controls(&mut self, control: impl Fn(&T) -> Option<SharedString> + 'static) {
        self.custom_controls = Some(Rc::new(control));
    }

    fn is_separator(&self, id: &T) -> bool {
        self.separators.as_ref().is_some_and(|separator| separator(id))
    }

    /// For the owner's next frame, which shows the menu.
    pub fn set_menu_row(&mut self, row: Option<T>) {
        self.menu_row = row;
    }

    pub fn hover_painting(mut self, on: bool) -> Self {
        self.hover_painting = on;
        self
    }

    pub fn always_focused(mut self, on: bool) -> Self {
        self.always_focused = on;
        self
    }

    /// A file with nested children still opens on Enter or double click.
    /// Its disclosure control and arrow keys continue to expand the branch.
    pub fn set_actionable_branches(&mut self, check: impl Fn(&T) -> bool + 'static) {
        self.actionable = Some(Rc::new(check));
    }
    fn actionable(&self, row: &TreeRow<T>) -> bool {
        row.leaf || self.actionable.as_ref().is_some_and(|check| check(&row.id))
    }

    /// The rows for which Enter is an action's, reported as [`TreeEvent::Entered`].
    pub fn set_enter_rows(&mut self, check: impl Fn(&T) -> bool + 'static) {
        self.enter_rows = Some(Rc::new(check));
    }

    /// Leaves Enter to the dialog around, whose default button it presses: a tree without a handler of its own for it
    /// (`EditSourceOnEnterKeyHandler`).
    pub fn leave_enter_to_dialog(&mut self) {
        self.enter_for_dialog = true;
    }

    /// JTree.setToggleClickCount and single-click file activation are independent.
    pub fn set_single_click_dirs(&mut self, directories: bool) {
        self.single_click_dirs = directories;
    }

    /// A changes tree's double click (`ChangesTree`): its handler takes any row and no row
    /// toggles. Enter keeps the tree's own rule: a leaf activates, a folder toggles.
    pub fn set_double_click_any_row(&mut self, on: bool) {
        self.double_click_any_row = on;
    }

    pub fn set_search_text(&mut self, text: impl Fn(&T) -> String + 'static) {
        self.set_dynamic_search_text(move |id, _| text(id));
    }

    /// What is copied of a selected row, where it isn't the text that the speed search looks at (`convertValueToText`): told the
    /// row's ancestors from the top, then itself. Nothing is copied where the text is empty.
    pub fn set_copied_text(&mut self, text: impl Fn(&[T], &App) -> String + 'static) {
        self.copied_text = Some(Rc::new(text));
    }

    /// The same for texts that are read from the app's state.
    pub fn set_dynamic_search_text(&mut self, text: impl Fn(&T, &App) -> String + 'static) {
        self.search_text = Some(Rc::new(text));
    }

    /// How the speed search matches (`SpeedSearchBase.setComparator`).
    pub fn set_comparator(&mut self, comparator: Comparator) {
        self.speed_search = SpeedSearch::new(comparator);
    }

    /// The speed search also finds what is in collapsed nodes, and expands those (`TreeSpeedSearch.setCanExpand`).
    pub fn set_search_expands(&mut self, on: bool) {
        self.search_expands = on;
        self.rebuild_rows();
    }

    /// A field outside the tree has its search ([`SpeedSearchHost::select_match`]), and typing in the tree starts none
    /// (`SpeedSearchBase.isSpeedSearchEnabled`).
    pub fn set_searched_from_field(&mut self) {
        self.searched_from_field = true;
    }

    /// The nodes that the speed search goes through.
    fn search_id(&self, index: usize) -> &T {
        if self.search_expands { &self.all_nodes[index] } else { &self.rows[index].id }
    }

    /// The speed search selects what matches best, also where it doesn't show yet (`canExpand` and
    /// `SpeedSearchObjectWithWeight.findElement`), with the comparator given. `pick` chooses one of those that match as
    /// well as each other: all of the tree's, if none matches.
    pub fn set_best_match(&mut self, comparator: Comparator, pick: impl Fn(&[T]) -> usize + 'static) {
        self.speed_search = SpeedSearch::new(comparator);
        self.best_match = Some(Rc::new(pick));
    }

    /// The speed search's popup shows above another component that starts here (`getComponentLocationOnScreen`).
    pub fn set_search_origin(&mut self, origin: Point<Pixels>) {
        self.search_origin = Some(origin);
    }

    /// A click on a row activates it, if it isn't left of what the row shows (`ClickListener`).
    pub fn set_click_opens(&mut self, on: bool) {
        self.click_opens = on;
    }

    fn mouse_up(&mut self, index: usize, event: &gpui::MouseUpEvent, window: &Window, cx: &mut Context<Self>) {
        let pressed = self.pressed.take() == Some(index);
        let clicked = self.click.release(event);
        let Some(row) = self.rows.get(index).filter(|_| pressed) else { return };
        if self.opens.is_some() {
            let id = row.id.clone();
            if !cx.has_active_drag() {
                self.opening_click(id, event.click_count, cx);
            }
            return;
        }
        if !self.click_opens {
            // `DoubleClickListener`, unless the cell took the click (`InputEvent.consume`).
            let opens = self.double_click_any_row || self.actionable(row);
            if clicked && event.click_count == 2 && opens && !self.popup && !window.default_prevented() {
                cx.emit(TreeEvent::Activated(row.id.clone()));
            }
            return;
        }
        let scroll = f32::from(self.scroll_handle.0.borrow().base_handle.offset().x);
        let x = f32::from(event.position.x - self.origin.x) - scroll;
        if x >= self.layout().renderer_x(row.depth) {
            cx.emit(TreeEvent::Activated(row.id.clone()));
        }
    }

    /// Whether the speed search's popup shows.
    pub fn is_searching(&self) -> bool {
        self.speed_search.is_active()
    }

    /// Whether the node is in the tree, though it may not show.
    pub fn contains(&self, id: &T) -> bool {
        contains(&self.roots, id)
    }

    /// Selects a node, expanding those it is in (`TreeUtil.selectPath`, `expandPath`).
    pub fn reveal_path(&mut self, id: T, cx: &mut Context<Self>) {
        self.expand_to(&id, cx);
        self.select_path(id, cx);
    }

    /// The same without a jump to the middle when the row doesn't show (`TreeUtil.selectPath` with `center` off).
    pub fn reveal_path_nearby(&mut self, id: T, cx: &mut Context<Self>) {
        self.expand_to(&id, cx);
        self.select_path_nearby(id, false, cx);
    }

    /// Expands a node and those it is in (`JTree.expandPath`).
    pub fn expand_path(&mut self, id: &T, cx: &mut Context<Self>) {
        self.expand_to(id, cx);
        if find(&self.roots, id).is_some_and(|node| !node.children.is_empty()) {
            self.set_expanded(id.clone(), true, cx);
        }
    }

    /// Expands the nodes that `id` is in.
    fn expand_to(&mut self, id: &T, cx: &mut Context<Self>) {
        let mut found = Vec::new();
        ancestors(&self.roots, id, &mut found);
        self.expand_all_of(found, cx);
    }

    /// Whether any part of the row shows in the view.
    fn row_shows(&self, index: usize) -> bool {
        let offset = -f32::from(self.scroll_handle.0.borrow().base_handle.offset().y);
        let (top, height) = self.row_place(index);
        offset < top + height && top < offset + self.view_height
    }

    /// `AsyncTreeModel`: nodes that change places with others below the same one are collapsed.
    pub fn collapses_moved(mut self) -> Self {
        self.collapses_moved = true;
        self
    }

    /// `RestoreSelectionListener`: when all that was selected has gone, the nearest node above it is selected.
    pub fn restores_selection(mut self) -> Self {
        self.restores_selection = true;
        self
    }

    pub fn smart_expander(mut self, on: bool) -> Self {
        self.smart_expander = on;
        self
    }

    /// `setShowsRootHandles`: without them the top nodes have no expand control, nor room for one.
    pub fn root_handles(mut self, on: bool) -> Self {
        self.root_handles = on;
        self
    }

    pub fn set_layout(&mut self, layout: TreeLayout, cx: &mut Context<Self>) {
        if self.layout != layout {
            self.layout = layout;
            cx.notify();
        }
    }

    pub fn layout(&self) -> TreeLayout {
        // DefaultTreeUI.getPainter selects Control.Painter.COMPACT, the
        // classic painter with only its right child indent overridden.
        if self.appearance.compact && self.style == TreeStyle::Default {
            TreeLayout { right_indent: 0, ..self.layout }
        } else {
            self.layout
        }
    }

    /// The text shown when the tree has no rows (`StatusText`).
    pub fn set_empty_text(&mut self, text: Option<SharedString>, cx: &mut Context<Self>) {
        if self.empty_text != text || self.empty_lines.is_some() {
            self.empty_text = text;
            self.empty_lines = None;
            cx.notify();
        }
    }

    /// The same with links, or of more than one line.
    pub fn set_empty_lines(&mut self, lines: impl Fn(&App) -> Vec<crate::status_text::StatusLine> + 'static, cx: &mut Context<Self>) {
        self.empty_lines = Some(Rc::new(lines));
        cx.notify();
    }

    /// Replaces the structure, keeping the expansion and the selection where their nodes remain.
    pub fn set_roots(&mut self, roots: Vec<TreeNode<T>>, cx: &mut Context<Self>) {
        let before = std::mem::replace(&mut self.roots, roots);
        if self.editing.as_ref().is_some_and(|editing| !contains(&self.roots, &editing.id)) {
            self.cancel_editing(cx);
        }
        if self.collapses_moved {
            let mut moved = HashSet::new();
            moved_nodes(&before, &self.roots, &mut moved);
            self.expanded.retain(|id| !moved.contains(id));
            // The others stay selected; the lead alone is selected again when none are left.
            if self.selected.iter().chain(&self.also_selected).any(|id| !moved.contains(id)) {
                self.retain_selected(|id| !moved.contains(id));
            } else {
                self.also_selected.clear();
            }
        }
        if let Some(heights) = &self.row_heights {
            heights.measured.borrow_mut().clear();
        }
        self.rebuild_rows();
        // `removeDescendantSelectedPaths`: what has gone isn't selected any more, and the last one left leads if the lead has.
        let roots = std::mem::take(&mut self.roots);
        self.anchor.take_if(|id| !contains(&roots, id));
        let gone = self.retain_selected(|id| contains(&roots, id));
        self.roots = roots;
        if !gone.is_empty() {
            if self.selected.is_none() && self.restores_selection {
                // The nearest node above that is left, of the one that goes last (`AsyncTreeModel` updates a node's children
                // before theirs), or the first one.
                let left = |id: &T| {
                    let mut above = Vec::new();
                    path_to(&before, id, &mut above);
                    let mut shown = above.iter().rev().filter_map(|id| self.rows.iter().position(|row| row.id == *id));
                    shown.next().map(|index| (self.rows[index].depth, index))
                };
                let left = gone.iter().filter_map(left).max().map_or(0, |(_, index)| index);
                self.selected = self.rows.get(left).map(|row| row.id.clone());
                self.anchor = self.selected.clone();
                self.selection_changed(cx);
            }
        }
        cx.notify();
    }

    /// Gives nodes another id, as when a file is renamed: they stay selected and expanded. Followed by [`Self::set_roots`].
    pub fn rename_ids(&mut self, renamed: impl Fn(&T) -> Option<T>) {
        let rename = |id: &mut T| {
            if let Some(new) = renamed(id) {
                *id = new;
            }
        };
        self.selected.iter_mut().chain(&mut self.also_selected).chain(&mut self.anchor).for_each(rename);
        self.expanded = std::mem::take(&mut self.expanded).into_iter().map(|id| renamed(&id).unwrap_or(id)).collect();
    }

    pub fn roots(&self) -> &[TreeNode<T>] {
        &self.roots
    }

    pub fn rows(&self) -> &[TreeRow<T>] {
        &self.rows
    }

    pub fn is_expanded(&self, id: &T) -> bool {
        self.expanded.contains(id)
    }

    pub fn expanded(&self) -> &HashSet<T> {
        &self.expanded
    }

    /// Expands or collapses a node. The nodes under one that collapses collapse too, and a selection there goes to it
    /// (`JTree.removeDescendantSelectedPaths`).
    pub fn set_expanded(&mut self, id: T, expanded: bool, cx: &mut Context<Self>) {
        let changed = if expanded { self.expanded.insert(id.clone()) } else { self.expanded.remove(&id) };
        if !changed {
            return;
        }
        self.interrupt_editing(cx);
        let mut under = Vec::new();
        let mut takes_selection = false;
        if let Some(node) = find(&self.roots, &id) {
            if expanded {
                if let [only] = node.children.as_slice()
                    && self.smart_expander
                    && !only.leaf
                {
                    let only = only.id.clone();
                    self.set_expanded(only, true, cx);
                }
            } else {
                under = expanded_under(node, &self.expanded);
                let inside: HashSet<T> = self.selection_order().into_iter().filter(|id| contains(&node.children, id)).collect();
                takes_selection = !self.retain_selected(|id| !inside.contains(id)).is_empty();
            }
        }
        for id in under {
            self.expanded.remove(&id);
            cx.emit(TreeEvent::ExpansionChanged(id));
        }
        self.rebuild_rows();
        cx.emit(TreeEvent::ExpansionChanged(id.clone()));
        if takes_selection {
            self.anchor = Some(id.clone());
            self.add_selected(id);
            self.selection_changed(cx);
        }
        cx.notify();
    }

    pub fn toggle(&mut self, id: &T, cx: &mut Context<Self>) {
        let expanded = self.expanded.contains(id);
        self.set_expanded(id.clone(), !expanded, cx);
    }

    /// Expands or collapses the last selected row, unless it is a leaf (`BasicTreeUI`'s action "toggle").
    pub fn toggle_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(row) = self.selected_index().map(|index| &self.rows[index]).filter(|row| !row.leaf) {
            self.toggle(&row.id.clone(), cx);
        }
    }

    /// Expands nodes without reporting each (the owner's initial state, `TreeUtil.expandAll`).
    pub fn expand_all_of(&mut self, ids: impl IntoIterator<Item = T>, cx: &mut Context<Self>) {
        self.interrupt_editing(cx);
        self.expanded.extend(ids);
        self.rebuild_rows();
        cx.notify();
    }

    /// Every node that is not a leaf, expanded (`ExpandAllAction`).
    pub fn expand_all(&mut self, cx: &mut Context<Self>) {
        fn all<T: Clone>(nodes: &[TreeNode<T>], out: &mut Vec<T>) {
            for node in nodes.iter().filter(|node| !node.leaf) {
                out.push(node.id.clone());
                all(&node.children, out);
            }
        }
        let mut ids = Vec::new();
        all(&self.roots, &mut ids);
        self.expand_all_of(ids, cx);
    }

    /// Replaces the expansion, as an owner restores it (`TreeState.applyTo`).
    pub fn set_expanded_set(&mut self, expanded: HashSet<T>, cx: &mut Context<Self>) {
        self.interrupt_editing(cx);
        self.expanded = expanded;
        self.rebuild_rows();
        cx.notify();
    }

    /// The selected nodes in the order they were selected, a range's from the top down (`getSelectionPaths`).
    pub fn selection_order(&self) -> Vec<T> {
        let (before, after) = self.also_selected.split_at(self.before_lead.min(self.also_selected.len()));
        before.iter().chain(&self.selected).chain(after).cloned().collect()
    }

    /// Selects `order` instead of what is selected, with `lead`, which is among it if there is one.
    fn set_selection_order(&mut self, mut order: Vec<T>, lead: Option<T>) {
        self.before_lead = order.iter().position(|id| Some(id) == lead.as_ref()).unwrap_or(order.len());
        order.retain(|id| Some(id) != lead.as_ref());
        self.also_selected = order;
        self.selected = lead;
    }

    /// Selects a node beside the others (`addSelectionPath`), as the lead.
    fn add_selected(&mut self, id: T) {
        let mut order = self.selection_order();
        order.retain(|selected| *selected != id);
        order.push(id.clone());
        self.set_selection_order(order, Some(id));
    }

    /// Takes the selected nodes out that `keeps` says no to, and gives them. The last one left leads if the lead has gone.
    fn retain_selected(&mut self, keeps: impl Fn(&T) -> bool) -> Vec<T> {
        let (kept, gone): (Vec<T>, Vec<T>) = self.selection_order().into_iter().partition(keeps);
        if !gone.is_empty() {
            let lead = self.selected.take().filter(|lead| kept.contains(lead)).or_else(|| kept.last().cloned());
            self.set_selection_order(kept, lead);
        }
        gone
    }

    /// Replaces the structure, the expansion and the selection at once, the last one selected the lead (`TreeState.applyTo`).
    pub fn set_state(&mut self, roots: Vec<TreeNode<T>>, expanded: HashSet<T>, selected: Vec<T>, cx: &mut Context<Self>) {
        let changed = self.selection_order() != selected;
        self.roots = roots;
        self.expanded = expanded;
        let lead = self.selected.take().filter(|_| !changed).or_else(|| selected.last().cloned());
        self.set_selection_order(selected, lead);
        let roots = &self.roots;
        if self.anchor.take_if(|id| changed || !contains(roots, id)).is_some() || self.anchor.is_none() {
            self.anchor = self.selected.clone();
        }
        self.rebuild_rows();
        if changed {
            self.selection_changed(cx);
        }
        cx.notify();
    }

    /// Moves the selection a row down or up (`selectNext`, `selectPrevious`), as the owner's
    /// other components forward the arrows.
    pub fn move_selection(&mut self, down: bool, cx: &mut Context<Self>) {
        let next = match (self.selected_index(), down) {
            (None, _) => 0,
            (Some(index), true) => index + 1,
            (Some(index), false) => index.saturating_sub(1),
        };
        self.select_index(next, cx);
    }

    /// Goes a row down or up as the tree's own arrow keys do, which its owner's other components hand on to it.
    pub fn press_arrow(&mut self, down: bool, cx: &mut Context<Self>) {
        if !self.search_navigate(if down { "down" } else { "up" }, cx) && !self.step_to_leaf(down, cx) {
            self.step(down, false, cx);
        }
    }

    /// Makes Up, Down, Home and End stop at rows without children only (`GitBranchesTreeUtil.selectNext` and the others), as they do in
    /// a popup's tree while it is filtered, or as usual again. Those that `is_leaf` is true for are also found where they don't show,
    /// and what they are in is opened.
    pub fn set_stops_at_leaves(&mut self, is_leaf: Option<Rc<dyn Fn(&T) -> bool>>) {
        self.stops_at_leaves = is_leaf;
    }

    /// Goes to the next stop below or above the selection. Returns whether there was one; the keys do as usual without one.
    fn step_to_leaf(&mut self, down: bool, cx: &mut Context<Self>) -> bool {
        let Some(leaves) = self.leaves() else { return false };
        let selected = self.selected.as_ref();
        // `selectRow`.
        let mut row = self.selected_index();
        let next = loop {
            row = match (row, down) {
                (None, true) => Some(0),
                (Some(row), true) => Some(row + 1),
                (Some(row), false) => row.checked_sub(1),
                (None, false) => None,
            };
            let Some(row) = row.and_then(|row| self.rows.get(row)) else { break None };
            if self.is_separator(&row.id) {
                continue;
            }
            if row.leaf {
                break Some(row.id.clone());
            }
            if leaves.next(&row.id, down).is_some() {
                // `selectNextLeaf`: from what is selected, not from the row.
                break selected.and_then(|selected| leaves.next(selected, down));
            }
        };
        self.stop_at(next, cx)
    }

    /// Goes to the first or the last stop.
    fn go_to_last_leaf(&mut self, last: bool, cx: &mut Context<Self>) -> bool {
        let Some(leaves) = self.leaves() else { return false };
        let row = if last { self.rows.last() } else { self.rows.first() };
        let row = row.filter(|row| row.leaf && !self.is_separator(&row.id)).map(|row| row.id.clone());
        let next = row.or_else(|| if last { leaves.last(0..leaves.nodes.len()) } else { leaves.first(0..leaves.nodes.len()) });
        self.stop_at(next, cx)
    }

    fn stop_at(&mut self, next: Option<T>, cx: &mut Context<Self>) -> bool {
        let Some(next) = next else { return false };
        self.expand_to(&next, cx);
        self.select(Some(next), cx);
        true
    }

    /// The nodes in order, where the keys stop at leaves only.
    fn leaves(&self) -> Option<Leaves<T>> {
        fn collect<T: TreeId>(nodes: &[TreeNode<T>], is_leaf: &dyn Fn(&T) -> bool, all: &mut Vec<(T, bool, usize)>) {
            for node in nodes {
                let at = all.len();
                all.push((node.id.clone(), node.leaf && is_leaf(&node.id), 0));
                collect(&node.children, is_leaf, all);
                all[at].2 = all.len();
            }
        }
        let is_leaf = self.stops_at_leaves.as_ref()?;
        let mut nodes = Vec::new();
        collect(&self.roots, &|id| !self.is_separator(id) && is_leaf(id), &mut nodes);
        Some(Leaves { nodes })
    }

    /// The scroll pane's range, shared with its scroll bar.
    pub fn scroll_range(&self, cx: &App) -> std::rc::Rc<std::cell::Cell<ScrollRange>> {
        self.scrollbar.read(cx).range()
    }

    /// Rows fade towards the view's edges (`GradientViewport`).
    pub fn set_edges(&mut self, edges: impl Fn(&App) -> GradientEdges + 'static) {
        self.edges = Some(Rc::new(edges));
    }

    /// A header at the top of a tree whose edges fade (`GradientViewport.getHeader`): its height and what it shows, or none
    /// where the tree is scrolled to now. The rows under it still take the mouse.
    pub fn set_header(&mut self, header: impl Fn(&Self, &mut Window, &mut App) -> Option<(f32, AnyElement)> + 'static) {
        self.header = Some(Rc::new(header));
    }

    /// The top node that the row `y` below the view's top is in, or the row closest to there (`getClosestPathForLocation`).
    pub fn top_node_at(&self, y: f32) -> Option<&T> {
        let scrolled = -f32::from(self.scroll_handle.0.borrow().base_handle.offset().y);
        let closest = self.row_at(scrolled + y).min(self.rows.len().checked_sub(1)?);
        let top = self.rows.first()?.depth;
        self.rows[..=closest].iter().rev().find(|row| row.depth <= top).map(|row| &row.id)
    }

    /// Whether it is scrolled down.
    pub fn is_scrolled_down(&self) -> bool {
        self.scroll_handle.0.borrow().base_handle.offset().y < px(0.)
    }

    /// Every node collapsed (`CollapseAllAction`).
    pub fn collapse_all(&mut self, cx: &mut Context<Self>) {
        self.interrupt_editing(cx);
        self.expanded.clear();
        self.rebuild_rows();
        cx.notify();
    }

    /// TreeUtil.collapseAll(strict=false, keepSelectionLevel=1). With a single
    /// top-level node, keep it open and normalize the selection to its first child level.
    pub fn collapse_to_top(&mut self, cx: &mut Context<Self>) {
        self.collapse(self.roots.len() == 1, cx);
    }

    /// `TreeUtil.collapseAll(strict = true, keepSelectionLevel = 1)`, as `DefaultTreeExpander` does it: every node, and what
    /// was selected gives way to the top one it is in.
    pub fn collapse_all_to_top(&mut self, cx: &mut Context<Self>) {
        self.collapse(false, cx);
    }

    fn collapse(&mut self, keep_root: bool, cx: &mut Context<Self>) {
        if self.rows.len() <= 1 {
            return;
        }
        self.interrupt_editing(cx);
        let level = if keep_root { 2 } else { 1 };
        let selected = self.selected_index().and_then(|i| self.rows[..=i].iter().rev().find(|r| r.depth <= level)).map(|r| r.id.clone());
        self.expanded.clear();
        if keep_root {
            self.expanded.insert(self.roots[0].id.clone());
        }
        self.rebuild_rows();
        self.select(selected, cx);
        self.reveal_selection(true);
        cx.notify();
    }

    pub fn reveal_selection(&self, center: bool) {
        if let Some(index) = self.selected_index() {
            self.scroll_handle.scroll_to_item(index, if center { ScrollStrategy::Center } else { ScrollStrategy::Nearest });
        }
    }

    pub fn selected(&self) -> Option<&T> {
        self.selected.as_ref()
    }

    /// Allows selecting several rows (`TreeSelectionModel.DISCONTIGUOUS_TREE_SELECTION`): a
    /// Cmd (Ctrl) click toggles a row, a Shift click selects the rows from the anchor.
    pub fn set_multiple_selection(&mut self, multiple: bool) {
        self.multiple = multiple;
    }

    /// The selected rows from the top down, the lead among them.
    pub fn selection(&self) -> Vec<&T> {
        if self.also_selected.is_empty() {
            return self.selected.iter().filter(|id| self.rows.iter().any(|row| row.id == **id)).collect();
        }
        let selected: HashSet<&T> = self.selected.iter().chain(&self.also_selected).collect();
        self.rows.iter().map(|row| &row.id).filter(|id| selected.contains(id)).collect()
    }

    pub fn is_selected(&self, id: &T) -> bool {
        self.selected.as_ref() == Some(id) || self.also_selected.contains(id)
    }

    pub fn hovered(&self) -> Option<&T> {
        self.hovered.as_ref()
    }

    /// Selects a node and scrolls to it.
    pub fn select(&mut self, id: Option<T>, cx: &mut Context<Self>) {
        self.set_selected(id, true, cx);
    }

    /// `TreeUtil.selectPath`: selects a node, in the middle of the view if none of it showed, else
    /// with [`ROW_PADDING`] rows before and after it in view.
    pub fn select_path(&mut self, id: T, cx: &mut Context<Self>) {
        self.select_path_nearby(id, true, cx);
    }

    fn select_path_nearby(&mut self, id: T, center: bool, cx: &mut Context<Self>) {
        self.set_selected(Some(id), false, cx);
        let Some(index) = self.selected_index() else { return };
        let handle = self.scroll_handle.0.borrow().base_handle.clone();
        let (top, height) = (-f32::from(handle.offset().y), f32::from(handle.bounds().size.height));
        let (row_top, row_height) = self.row_place(index);
        let row_bottom = row_top + row_height;
        let padded_top = index.checked_sub(ROW_PADDING).map(|index| self.row_place(index).0);
        if center && (height <= 0. || row_bottom <= top || row_top >= top + height) {
            self.center_row = Some(index);
        } else if padded_top.is_none_or(|padded_top| padded_top < top) {
            self.scroll_handle.scroll_to_item(index.saturating_sub(ROW_PADDING), ScrollStrategy::Nearest);
        } else {
            self.scroll_handle.scroll_to_item((index + ROW_PADDING).min(self.rows.len() - 1), ScrollStrategy::Nearest);
        }
    }

    /// `select_path` in a view that hasn't shown yet, which has no visible row.
    pub fn select_path_centered(&mut self, id: T, cx: &mut Context<Self>) {
        self.set_selected(Some(id), false, cx);
        self.center_row = self.selected_index();
        cx.notify();
    }

    /// Selects a node, expanding those it is in, and scrolls to it both ways (`setSelectionPath` and
    /// `Tree.scrollPathToVisible`).
    pub fn select_visible_path(&mut self, id: T, cx: &mut Context<Self>) {
        self.select_and_scroll(id, false, cx);
    }

    /// The same with the row in the middle of the view, even if it is in view already.
    pub fn select_path_in_middle(&mut self, id: T, cx: &mut Context<Self>) {
        self.select_and_scroll(id, true, cx);
    }

    fn select_and_scroll(&mut self, id: T, centered: bool, cx: &mut Context<Self>) {
        self.expand_to(&id, cx);
        self.set_selected(Some(id), false, cx);
        self.visible_row = self.selected_index().map(|index| (index, centered));
        cx.notify();
    }

    /// `TreeUtil.internalScroll` in a view of the size `view`: shows a row with two rows above and below it, or in the
    /// middle if `centered` or the view is low, and its renderer from its control on, as far as half the view's width
    /// or all of it.
    fn scroll_to_visible(&self, (index, centered): (usize, bool), view: gpui::Size<Pixels>, bar_room: f32, window: &Window, cx: &App) {
        let Some(row) = self.rows.get(index) else { return };
        let base = self.scroll_handle.0.borrow().base_handle.clone();
        let (width, height) = (f32::from(view.width), f32::from(view.height));
        let tree_height = height + f32::from(base.max_offset().y);
        let (row_top, row_height) = self.row_place(index);

        let (left, shown) = if self.scrolls_sideways || centered {
            let left = (self.layout.renderer_x(row.depth) - CONTROL_ROOM).max(0.);
            let renderer = self.cell_width.as_ref().map_or(0., |cell_width| cell_width(row, window, cx));
            let most = if centered { width } else { (width / 2.).floor() };
            (left, if left > 0. { (renderer + CONTROL_ROOM).min(most) } else { width })
        } else {
            (-f32::from(base.offset().x), width)
        };
        let (mut top, mut bottom) = (row_top, row_top + row_height);
        if height > row_height && height < tree_height {
            let (above, shown) = if centered || height < row_height * 5. {
                (((height - row_height) / 2.).floor(), height)
            } else {
                (row_height * 2., row_height * 5.)
            };
            let first = top - above;
            (top, bottom) = (first.max(0.), (first + shown).min(tree_height));
        }
        // `JBViewport.scrollRectToVisible`: a horizontal bar over the rows leaves them its room.
        bottom += bar_room;

        let offset = base.offset();
        top = self.below_header(top, f32::from(offset.y));
        let x = f32::from(offset.x) + position_adjustment(width, shown, left + f32::from(offset.x));
        let y = f32::from(offset.y) + position_adjustment(height, bottom - top, top + f32::from(offset.y));
        base.set_offset(point(px(x).clamp(-base.max_offset().x, px(0.)), px(y).clamp(-base.max_offset().y, px(0.))));
    }

    /// Where to scroll to for what starts at `top`: a header leaves it its height if it is under it
    /// (`GradientViewport.scrollRectToVisible`).
    fn below_header(&self, top: f32, offset: f32) -> f32 {
        if top + offset < self.covered_top { top - self.covered_top } else { top }
    }

    /// The same in a view that has no size yet: the row goes to its top and the renderer's control to its left, if the tree
    /// scrolls sideways.
    fn scroll_before_shown(&self, index: usize, centered: bool) {
        let Some(row) = self.rows.get(index) else { return };
        let base = self.scroll_handle.0.borrow().base_handle.clone();
        let top = px(self.row_place(index).0);
        let x = if self.scrolls_sideways || centered {
            -px((self.layout.renderer_x(row.depth) - CONTROL_ROOM).max(0.)).min(base.max_offset().x)
        } else {
            base.offset().x
        };
        base.set_offset(point(x, -top.min(base.max_offset().y)));
    }

    /// `TreeUtil.showRowCentered`: scrolls to the rows from half a view's rows above the row, as many
    /// as the view shows (`scrollRectToVisible`: no further than it takes).
    fn show_centered(&mut self, index: usize) {
        let base = self.scroll_handle.0.borrow().base_handle.clone();
        let last = self.rows.len().saturating_sub(1);
        let scroll = -f32::from(base.offset().y);
        let row_at = |y: f32| self.row_at(y).min(last);
        let visible = row_at(scroll + self.view_height) - row_at(scroll) + 1;
        let top = index.saturating_sub((visible - 1) / 2);
        let bottom = (index + visible - 1).saturating_sub((visible - 1) / 2).min(last);
        let (top, (bottom, last_height)) = (self.row_place(top).0, self.row_place(bottom));
        let bottom = bottom + last_height;
        let top = self.below_header(top, -scroll);
        let target = if top < scroll { top } else { scroll.max(bottom - self.view_height).min(top.max(scroll)) };
        base.set_offset(gpui::point(base.offset().x, px(-target)));
    }

    /// Selects a node, scrolling to it when asked: a click selects without scrolling
    /// (`BasicTreeUI.selectPathForEvent`; `Tree.onPathSelected` scrolls only sideways), so a row
    /// cut off at the view's edge stays where it is.
    fn set_selected(&mut self, id: Option<T>, reveal: bool, cx: &mut Context<Self>) {
        self.anchor = id.clone();
        self.deselected_lead = None;
        if self.selected == id && self.also_selected.is_empty() {
            return;
        }
        self.also_selected.clear();
        self.selected = id.clone();
        if reveal && let Some(index) = self.selected_index() {
            self.scroll_handle.scroll_to_item(index, ScrollStrategy::Nearest);
        }
        self.selection_changed(cx);
        cx.notify();
    }

    /// `BasicTreeUI`'s selection listener ends the editing first.
    fn selection_changed(&mut self, cx: &mut Context<Self>) {
        self.interrupt_editing(cx);
        cx.emit(TreeEvent::SelectionChanged(self.selected.clone()));
    }

    /// Selects one node, without scrolling to it (`JTree.setSelectionRow`).
    pub(crate) fn select_alone(&mut self, id: T, cx: &mut Context<Self>) {
        self.set_selected(Some(id), false, cx);
    }

    /// Selects nodes (`JTree.setSelectionPaths`, which expands their ancestors while
    /// `expandsSelectedPaths`), the last one the lead and the anchor; nodes the tree doesn't
    /// hold are left out.
    pub fn select_many(&mut self, ids: Vec<T>, cx: &mut Context<Self>) {
        let mut found = Vec::new();
        for id in ids {
            let mut ancestors = Vec::new();
            if path_to(&self.roots, &id, &mut ancestors) {
                self.expanded.extend(ancestors);
                found.push(id);
            }
        }
        self.rebuild_rows();
        let lead = found.last().cloned();
        self.set_selection_order(found, lead);
        self.anchor = self.selected.clone();
        self.deselected_lead = None;
        self.selection_changed(cx);
        cx.notify();
    }

    /// The selected row closest to the middle of the view, which a popup for the selection is about.
    fn popup_row(&self) -> Option<usize> {
        let offset = f32::from(self.scroll_handle.0.borrow().base_handle.offset().y);
        let center = (self.view_height / 2.).floor() - offset;
        let selected = (0..self.rows.len()).filter(|&index| self.is_selected(&self.rows[index].id));
        selected.min_by_key(|&index| {
            let (top, height) = self.row_place(index);
            (top + (height / 2.).floor() - center).abs() as i32
        })
    }

    /// `ShowPopupMenuAction` for a tree: its menu for the selection, whose row comes into view first, else for what is in the
    /// middle of the view.
    fn show_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.popup_row() {
            self.visible_row = Some((index, false));
            self.menu_waits = true;
            return cx.notify();
        }
        let view = self.scroll_handle.0.borrow().base_handle.clone();
        let middle = view.bounds().center().map(|at| at.floor());
        let index = self.row_at(f32::from(middle.y - view.bounds().top() - view.offset().y));
        let index = Some(index).filter(|&index| index < self.rows.len());
        self.right_mouse_down(index, middle, window, cx);
    }

    /// Where a popup for the selection shows (`JBPopupFactory.guessBestPopupLocation`): 2 pixels
    /// into the selected row's renderer and a pixel above its bottom, in window coordinates.
    pub fn popup_location(&self) -> Option<Point<Pixels>> {
        let index = self.popup_row()?;
        let row = &self.rows[index];
        let base = self.scroll_handle.0.borrow().base_handle.clone();
        let scroll = f32::from(base.offset().y);
        let x = self.layout().renderer_x(row.depth) + 2.;
        let (top, height) = self.row_place(index);
        let y = top + height - 1. + scroll;
        Some(Point { x: self.origin.x + px(x), y: self.origin.y + px(y) })
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus_handle.is_focused(window)
    }

    fn selected_index(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.rows.iter().position(|row| &row.id == selected)
    }

    fn rebuild_rows(&mut self) {
        let rows = visible_rows(&self.roots, usize::from(self.root_handles), &self.expanded);
        if self.search_expands {
            self.all_nodes.clear();
            all_ids(&self.roots, &mut self.all_nodes);
        }
        self.rows = rows;
        self.place_rows();
        self.rows_generation += 1;
    }

    fn select_index(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.get(index.min(self.rows.len().saturating_sub(1))) {
            let id = row.id.clone();
            if self.actionable(row) && !self.popup && self.selected.as_ref() != Some(&id) {
                cx.emit(AutoScrollToSource { id: id.clone(), clicked: false });
            }
            // `TreeAction.select`, which `WideSelectionTreeUI` doesn't have.
            if self.popup || self.style != TreeStyle::Default {
                return self.select(Some(id), cx);
            }
            self.set_selected(Some(id), false, cx);
            self.visible_row = self.selected_index().map(|index| (index, false));
            cx.notify();
        }
    }

    /// `TreeAction.select`, extending the selection from its anchor if `extend`. Where one row can be selected, that is then the
    /// first from the anchor to `index`, which leads all the same.
    fn go_to(&mut self, index: usize, extend: bool, cx: &mut Context<Self>) {
        if !extend || self.popup {
            return self.select_index(index, cx);
        }
        if !self.multiple {
            let (Some(lead), anchor) = (self.rows.get(index).map(|row| row.id.clone()), self.anchor.clone()) else { return };
            let first = anchor.as_ref().and_then(|anchor| self.rows.iter().position(|row| row.id == *anchor));
            self.select_index(first.map_or(index, |first| first.min(index)), cx);
            if first.is_some_and(|first| first < index) {
                self.deselected_lead = Some(lead);
                self.visible_row = Some((index, false));
            }
            self.anchor = anchor.filter(|_| first.is_some()).or(self.anchor.take());
            return;
        }
        if index < self.rows.len() {
            self.extend_to(index, cx);
            self.visible_row = Some((index, false));
        }
    }

    /// Selects the rows from the anchor to this one, which leads (`setSelectionInterval`), or the row alone where the anchor
    /// doesn't show.
    fn extend_to(&mut self, index: usize, cx: &mut Context<Self>) {
        self.extend_with(index, false, cx);
    }

    /// With `adds` (the menu shortcut key too) the others stay selected, and an anchor that isn't selected takes its rows out.
    fn extend_with(&mut self, index: usize, adds: bool, cx: &mut Context<Self>) {
        let lead = self.rows[index].id.clone();
        let anchor = self.anchor.as_ref().and_then(|anchor| self.rows.iter().position(|row| &row.id == anchor));
        let Some(anchor) = anchor else { return self.set_selected(Some(lead), false, cx) };
        let is_anchor_selected = self.is_selected(&self.rows[anchor].id);
        let range = &self.rows[anchor.min(index)..=anchor.max(index)];
        let mut order = if adds { self.selection_order() } else { Vec::new() };
        order.retain(|id| !range.iter().any(|row| row.id == *id));
        if !adds || is_anchor_selected {
            order.extend(range.iter().map(|row| row.id.clone()));
        } else {
            order.push(lead.clone());
        }
        self.set_selection_order(order, Some(lead));
        self.deselected_lead = None;
        self.selection_changed(cx);
        cx.notify();
    }

    /// One of `ACTIONS`, for the keymap. They are off while the speed search shows, which has keys of its own.
    fn perform_action(&mut self, action: &crate::PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        // Registered on the tree itself, so these work with the speed search too.
        if ERROR_ACTIONS.contains(&action.id.as_ref()) {
            return self.select_error_stripe(action.id == ERROR_ACTIONS[0], cx);
        }
        if action.id == crate::SHOW_CONTEXT_MENU {
            return self.show_menu(window, cx);
        }
        if self.speed_search.is_active() {
            return cx.propagate();
        }
        match action.id.as_ref() {
            "Tree-selectFirst" => self.select_first(&SelectFirst, window, cx),
            "Tree-selectFirstExtendSelection" => self.go_to(0, true, cx),
            "Tree-selectLast" => self.select_last(&SelectLast, window, cx),
            "Tree-selectLastExtendSelection" => self.go_to(self.rows.len().saturating_sub(1), true, cx),
            "Tree-selectPrevious" => self.select_previous(&SelectPrevious, window, cx),
            "Tree-selectPreviousExtendSelection" => self.step(false, true, cx),
            "Tree-selectNext" => self.select_next(&SelectNext, window, cx),
            "Tree-selectNextExtendSelection" => self.step(true, true, cx),
            "Tree-selectParentNoCollapse" => match self.lead_index() {
                Some(index) => self.select_parent(index, cx),
                None => self.select_index(0, cx),
            },
            "Tree-selectParent" => self.collapse_selected(&CollapseSelected, window, cx),
            "Tree-selectChild" => self.expand_selected(&ExpandSelected, window, cx),
            "Tree-scrollUpChangeSelection" => self.page(false, false, cx),
            "Tree-scrollUpExtendSelection" => self.page(false, true, cx),
            "Tree-scrollDownChangeSelection" => self.page(true, false, cx),
            "Tree-scrollDownExtendSelection" => self.page(true, true, cx),
            "Tree-selectNextSibling" => self.select_sibling(true, cx),
            "Tree-selectPreviousSibling" => self.select_sibling(false, cx),
            "Tree-startEditing" => self.edit_lead(window, cx),
            _ => cx.propagate(),
        }
    }

    /// `TreeAction.selectNextSibling` and `selectPreviousSibling`.
    fn select_sibling(&mut self, down: bool, cx: &mut Context<Self>) {
        let Some(lead) = self.lead_index() else { return };
        let depth = self.rows[lead].depth;
        let beside = |index: &usize| self.rows[*index].depth <= depth;
        let next = if down { (lead + 1..self.rows.len()).find(beside) } else { (0..lead).rev().find(beside) };
        if let Some(sibling) = next.filter(|&index| self.rows[index].depth == depth) {
            self.select_index(sibling, cx);
        }
    }

    /// `getLeadSelectionRow`.
    fn lead_index(&self) -> Option<usize> {
        let deselected = self.deselected_lead.as_ref().and_then(|lead| self.rows.iter().position(|row| row.id == *lead));
        deselected.or_else(|| self.selected_index())
    }

    /// `TreeAction.lineDown` and `lineUp`.
    fn step(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        if self.keeps_rows_around && !extend {
            return self.step_with_rows_around(down, cx);
        }
        if let Some(next) = self.step_from(self.lead_index(), down) {
            self.go_to(next, extend, cx);
        }
    }

    /// `TreeAction.pageDown` and `pageUp`: a view's rows further, less four.
    fn page(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        if self.keeps_rows_around && !extend {
            return self.page_with_rows_around(down, cx);
        }
        let last = self.rows.len().saturating_sub(1);
        let Some(lead) = self.lead_index() else { return self.go_to(if down { last } else { 0 }, extend, cx) };
        let (top, row_height) = self.row_place(lead);
        let height = (self.view_height - row_height * 4.).max(1.);
        let at = if down { top + row_height + height } else { top - height };
        let next = self.row_at(at).min(last);
        if next != lead {
            self.go_to(next, extend, cx);
        }
    }

    /// The arrows keep [`ROW_PADDING`] rows past the chosen one in view, and Page Up and Page Down turn whole pages, as in a
    /// `SimpleTree` with a look of its own (`TreeUtil.installActions`).
    pub fn keeps_rows_around(mut self) -> Self {
        self.keeps_rows_around = true;
        self
    }

    /// `TreeUtil.moveDown` and `moveUp`.
    fn step_with_rows_around(&mut self, down: bool, cx: &mut Context<Self>) {
        let last = self.rows.len() as isize - 1;
        let lead = self.lead_index().map_or(-1, |lead| lead as isize);
        let padding = ROW_PADDING as isize;
        if down && lead < last {
            self.show_and_select(lead + 1, lead + 1 + padding, lead + 1, cx);
        } else if !down && lead > 0 {
            self.show_and_select(lead - 1 - padding, lead - 1, lead - 1, cx);
        }
    }

    /// `TreeUtil.movePageDown` and `movePageUp`.
    fn page_with_rows_around(&mut self, down: bool, cx: &mut Context<Self>) {
        let Some(last) = self.rows.len().checked_sub(1) else { return };
        let scroll = -f32::from(self.scroll_handle.0.borrow().base_handle.offset().y);
        let row_at = |y: f32| self.row_at(y).min(last);
        let visible = (row_at(scroll + self.view_height) - row_at(scroll) + 1) as isize;
        // `getFirstVisibleRow`: the first that shows whole.
        let first = (0..=last).find(|&row| {
            let (top, height) = self.row_place(row);
            scroll <= top && top + height <= scroll + self.view_height
        });
        let first = first.map_or(-1, |row| row as isize);
        let selected = self.selected_index().map_or(-1, |row| row as isize);
        let by = if down { visible - 1 } else { 1 - visible };
        let row = (selected + by).clamp(0, last as isize);
        self.show_and_select(first + by, first + by + visible - 1, row, cx);
    }

    /// `TreeUtil.showAndSelect`: selects a row, scrolled so that the rows from `top` to `bottom` show, unless they do.
    fn show_and_select(&mut self, top: isize, bottom: isize, row: isize, cx: &mut Context<Self>) {
        let Some(id) = usize::try_from(row).ok().and_then(|row| self.rows.get(row)).map(|row| row.id.clone()) else { return };
        let last = self.rows.len() - 1;
        let place = |at: isize| self.row_place(if at > last as isize { row as usize } else { at.max(0) as usize });
        let (top, (bottom, height)) = (place(top).0, place(bottom.min(last as isize)));
        let bottom = bottom + height;
        let base = self.scroll_handle.0.borrow().base_handle.clone();
        let offset = base.offset();
        let scroll = -f32::from(offset.y);
        if top < scroll || bottom > scroll + self.view_height {
            let top = self.below_header(top, -scroll);
            let by = position_adjustment(self.view_height, bottom - top, top - scroll);
            base.set_offset(point(offset.x, px((by - scroll).min(0.))));
        }
        self.set_selected(Some(id), false, cx);
    }

    fn page_up(&mut self, _: &PageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.hide_search(cx);
        self.page(false, false, cx);
    }

    fn page_down(&mut self, _: &PageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.hide_search(cx);
        self.page(true, false, cx);
    }

    /// The next row that can be selected, down or up from `from` (`TreeAction`, skipping separators). Trees don't go round at their
    /// ends (`ide.tree.ui.cyclic.scrolling.allowed`).
    fn step_from(&self, from: Option<usize>, down: bool) -> Option<usize> {
        let count = self.rows.len();
        if count == 0 {
            return None;
        }
        let mut index = from;
        for _ in 0..count {
            let next = match (index, down) {
                (None, _) => 0,
                (Some(i), true) if i + 1 < count => i + 1,
                (Some(i), true) => return from.filter(|_| i + 1 >= count),
                (Some(0), false) => return from,
                (Some(i), false) => i - 1,
            };
            if !self.is_separator(&self.rows[next].id) {
                return Some(next);
            }
            index = Some(next);
        }
        None
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.press_arrow(true, cx);
    }

    fn select_previous(&mut self, _: &SelectPrevious, _: &mut Window, cx: &mut Context<Self>) {
        self.press_arrow(false, cx);
    }

    fn select_first(&mut self, _: &SelectFirst, _: &mut Window, cx: &mut Context<Self>) {
        if !self.search_navigate("home", cx) && !self.go_to_last_leaf(false, cx) {
            self.select_index(0, cx);
        }
    }

    fn select_last(&mut self, _: &SelectLast, _: &mut Window, cx: &mut Context<Self>) {
        if !self.search_navigate("end", cx) && !self.go_to_last_leaf(true, cx) {
            self.select_index(self.rows.len().saturating_sub(1), cx);
        }
    }

    /// `BasicTreeUI.Actions.selectAll`: every row, keeping the lead and the anchor where they show
    /// (the last row leads otherwise), without scrolling; a tree of single selection keeps its lead,
    /// or selects and shows the first row.
    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        // `TreeSpeedSearch.MySelectAllAction`, which takes Select All's shortcut while the popup
        // shows in a tree of several selections: the matching rows, or, when they are already the
        // selection, the anchor alone and then the first match from it.
        if self.multiple
            && !self.popup
            && let Some(text) = self.speed_search.text().map(|text| text.trim().to_owned())
        {
            let count = self.element_count();
            let matching: Vec<usize> = (0..count).filter(|&index| self.element_matches(index, &text, cx)).collect();
            if matching.is_empty() {
                return;
            }
            let selected: Vec<usize> = (0..count).filter(|&index| self.is_selected(self.search_id(index))).collect();
            if selected == matching {
                let anchor = self.anchor.clone();
                self.set_selected(anchor, false, cx);
                let found = self.find_element(&text, cx);
                self.update_search_selection(found, cx);
            } else {
                let current = self.find_element(&text, cx).unwrap_or(matching[0]);
                let ids: Vec<T> = matching.iter().map(|&index| self.search_id(index).clone()).collect();
                let lead = ids.last().cloned();
                self.set_selection_order(ids, lead);
                self.anchor = Some(self.search_id(current).clone());
                if self.search_expands {
                    // `setSelectionPaths` of a tree that expands what it selects (`expandsSelectedPaths`).
                    let mut above = Vec::new();
                    for id in self.also_selected.iter().chain(&self.selected) {
                        ancestors(&self.roots, id, &mut above);
                    }
                    self.expanded.extend(above);
                    self.rebuild_rows();
                }
                self.selection_changed(cx);
                cx.notify();
            }
            return;
        }
        if !self.multiple || self.popup {
            if self.selected.is_none() {
                self.select_index(0, cx);
            }
            return;
        }
        let shown = |id: &Option<T>, rows: &[TreeRow<T>]| id.as_ref().filter(|id| rows.iter().any(|row| &row.id == *id)).cloned();
        let lead = shown(&self.selected, &self.rows).unwrap_or_else(|| self.rows[self.rows.len() - 1].id.clone());
        let anchor = shown(&self.anchor, &self.rows).unwrap_or_else(|| self.rows[0].id.clone());
        self.set_selection_order(self.rows.iter().map(|row| row.id.clone()).collect(), Some(lead));
        self.anchor = Some(anchor);
        self.deselected_lead = None;
        self.selection_changed(cx);
        cx.notify();
    }

    /// `TreeAction.selectChild`: expands a collapsed node, or goes to the row after an expanded one or a leaf.
    fn expand_selected(&mut self, _: &ExpandSelected, _: &mut Window, cx: &mut Context<Self>) {
        // `SearchField.processKeyEvent`: Left and Right close the popup and go on.
        self.hide_search(cx);
        let Some(index) = self.lead_index() else { return self.select_index(0, cx) };
        let row = self.rows[index].clone();
        if row.leaf && self.popup {
            // A popup's leaf opens (its submenu).
            cx.emit(TreeEvent::Opened(row.id));
        } else if !row.leaf && !row.expanded {
            self.set_expanded(row.id, true, cx);
        } else if index + 1 < self.rows.len() {
            self.select_index(index + 1, cx);
        }
    }

    /// `TreeAction.selectParent`: collapses an expanded node, or goes to the parent; from a top row to the expanded one
    /// before it, else to the first.
    fn collapse_selected(&mut self, _: &CollapseSelected, _: &mut Window, cx: &mut Context<Self>) {
        self.hide_search(cx);
        let Some(index) = self.lead_index() else { return self.select_index(0, cx) };
        if self.rows[index].expanded {
            self.set_expanded(self.rows[index].id.clone(), false, cx);
        } else {
            self.select_parent(index, cx);
        }
    }

    /// `TreeAction.selectParent` without collapsing.
    fn select_parent(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(above) = row_above(&self.rows, index) {
            self.select_index(above, cx);
        }
    }

    fn activate_selected(&mut self, _: &ActivateSelected, window: &mut Window, cx: &mut Context<Self>) {
        // Enter closes the popup and goes on to the tree.
        self.hide_search(cx);
        if self.enter_for_dialog {
            return window.dispatch_action(Box::new(crate::dialog::ConfirmDialog), cx);
        }
        if let Some(index) = self.selected_index() {
            let id = &self.rows[index].id;
            if self.enter_rows.as_ref().is_some_and(|check| check(id)) {
                cx.emit(TreeEvent::Entered(id.clone()));
                return;
            }
            self.activate(index, cx);
        }
    }

    /// A double click or Enter: a leaf opens, other nodes toggle (`toggleClickCount` 2).
    fn activate(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(index).cloned() else { return };
        if self.opens.is_some() || self.actionable(&row) {
            cx.emit(TreeEvent::Activated(row.id));
        } else {
            self.toggle(&row.id, cx);
        }
    }

    /// `BasicTreeUI.Handler.mousePressed`: a press on the expand control toggles its node; a press
    /// elsewhere selects the row, and a second press activates it.
    fn mouse_down(&mut self, index: usize, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.enabled {
            return;
        }
        if self.opens.is_some() {
            // One with Shift closes things (`UIUtil.isCloseClick`).
            self.pressed = (!event.modifiers.shift).then_some(index);
            return;
        }
        window.focus(&self.focus_handle, cx);
        let Some(row) = self.rows.get(index).cloned() else { return };
        if self.is_separator(&row.id) {
            return;
        }
        // `BasicTreeUI.selectPathForEvent`: a toggle (the menu shortcut key) or an extension keeps
        // the other rows.
        let (toggle, extend) = (event.modifiers.secondary(cx), event.modifiers.shift);
        self.pressed = None;
        if !self.popup && self.multiple && extend {
            return self.extend_with(index, toggle, cx);
        }
        if !self.popup && toggle && !extend && (self.multiple || self.is_selected(&row.id)) {
            let lead = row.id.clone();
            let deselects = self.is_selected(&lead);
            if deselects {
                self.retain_selected(|id| *id != lead);
            } else {
                self.add_selected(lead.clone());
            }
            self.deselected_lead = deselects.then(|| lead.clone());
            self.anchor = Some(lead);
            self.selection_changed(cx);
            cx.notify();
            return;
        }
        if self.dragging.is_some() && !self.also_selected.is_empty() && self.is_selected(&row.id) {
            self.pressed_among = Some(row.id.clone());
            return;
        }
        self.set_selected(Some(row.id.clone()), false, cx);
        self.pressed = Some(index);
        self.click.press(event);
        if self.click_opens {
            return;
        }
        if self.popup {
            // `toggleClickCount` 1: a node toggles, a leaf is chosen.
            if row.leaf {
                cx.emit(TreeEvent::Activated(row.id));
            } else {
                self.toggle(&row.id, cx);
            }
        } else {
            let single = !self.actionable(&row) && self.single_click_dirs;
            // A node opens on press; what a double click runs waits for the release.
            if !self.double_click_any_row && !self.actionable(&row) && event.click_count == if single { 1 } else { 2 } {
                self.activate(index, cx);
            }
        }
    }

    /// `MyMouseListener.mousePressed`: a middle press selects its row too, unless that is selected.
    fn middle_mouse_down(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(id) = self.rows.get(index).map(|row| row.id.clone())
            && self.enabled
            && self.opens.is_none()
            && !self.is_selected(&id)
        {
            self.set_selected(Some(id), false, cx);
        }
    }

    /// `Tree.processMouseEvent`: a right click selects its row unless that row is selected, then
    /// the popup shows.
    fn right_mouse_down(&mut self, index: Option<usize>, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.enabled {
            return;
        }
        let id = index.and_then(|index| self.rows.get(index)).map(|row| row.id.clone());
        if self.opens.is_none() {
            window.focus(&self.focus_handle, cx);
            if id.as_ref().is_some_and(|id| !self.is_selected(id)) {
                self.set_selected(id.clone(), false, cx);
            }
        }
        cx.emit(TreeEvent::ContextMenu { id, position });
    }

    /// `AbstractExpandableItemsHandler.handleMouseEvent`: the hovered row becomes the key.
    fn row_hovered(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.focus_handle.is_focused(window);
        self.expandable.hover_key(self.hovered.clone(), focused, |this| &mut this.expandable, Self::expanded_details, window, cx);
    }

    /// `TreeExpandableItemsHandler`'s listeners: a change of the selection or of the rows makes
    /// the lead row the key when it is the only one selected (`updateSelection`), for a focused
    /// tree only; and the focus's.
    fn expandable_track(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.focus_handle.is_focused(window) && window.is_window_active();
        self.expandable.focus_changed(focused, |this| &mut this.expandable, Self::expanded_details, window, cx);
        let count = self.selected.iter().count() + self.also_selected.len();
        let seen = (self.selected.clone(), count, self.rows_generation);
        if seen != self.expandable_seen {
            self.expandable_seen = seen;
            let key = self.selected.clone().filter(|_| count == 1);
            self.expandable.selection_change(key, false, focused, |this| &mut this.expandable, Self::expanded_details, window, cx);
        }
    }

    /// `TreeExpandableItemsHandler.getCellRendererAndBounds`: the key row's renderer at its
    /// preferred width (`getPathBounds`), rounded as the tree's selection (`Tree.ARC`), over the
    /// row's background (`DefaultTreeUI.setBackground`).
    fn expanded_details(
        &mut self,
        key: &T,
        bounds: gpui::Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<crate::expandable_items::ExpandableDetails> {
        let (Some(width), Some(view_right)) = (self.cell_width.clone(), self.view_right) else {
            return None;
        };
        let index = self.rows.iter().position(|row| &row.id == key)?;
        if !self.expandable_enabled {
            return None;
        }
        let row = self.rows[index].clone();
        let row_height = self.row_place(index).1;
        let renderer_x = self.renderer_x(row.depth);
        let item = crate::expandable_items::ExpandedItem {
            cell: gpui::Bounds::new(
                gpui::point(bounds.origin.x + px(renderer_x), bounds.origin.y),
                gpui::size(px(width(&row, window, cx)), px(row_height)),
            ),
            visible_right: view_right,
            arc: 2. * f32::from(tree::selection_radius(cx.theme())),
            inset_right: 0.,
            border: crate::expandable_items::BORDER,
        };
        let theme = cx.theme();
        let focused = crate::popup_window::has_focus(&self.focus_handle, window) || self.always_focused;
        let selected = self.is_selected(&row.id);
        let hovered = self.hovered.as_ref() == Some(&row.id);
        // `DefaultTreeUI.getBackground`: the selection's, the hover's, the row's own, or the tree's. The hint
        // is a window of its own, filled with the tree's before (`doFillBackground`), which shows through a
        // translucent hover.
        let trees = crate::current_theme::tool_window::background(theme);
        let background = if selected {
            tree::selection_background(theme, focused)
        } else if self.hover_painting && hovered {
            crate::color_util::alpha_blending(tree::hover_background(theme), trees)
        } else {
            self.row_background.as_ref().and_then(|color| color(&row.id, cx)).unwrap_or(trees)
        };
        let state = CellState {
            index,
            depth: row.depth,
            leaf: row.leaf,
            expanded: row.expanded,
            selected,
            focused,
            lead: self.selected.as_ref() == Some(&row.id),
            speed_search: self.speed_search.shown_matcher(),
            hovered,
            row_height,
            x: self.renderer_x(row.depth),
        };
        // The renderer reads the cell here, in the tree's window; the hint only paints it.
        let painter = (self.renderer.clone())(&row, state, window, cx);
        Some(crate::expandable_items::ExpandableDetails { item, background, painter })
    }

    fn render_row(&self, index: usize, focused: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let row = self.rows[index].clone();
        let layout = self.layout();
        let height = self.row_place(index).1;
        // A separator: a line across the row's middle, 8 from the tree's sides
        // (`Popup.separatorInsets`), whatever the tree's insets.
        if self.is_separator(&row.id) {
            let color = theme.color_chain(&["Popup.separatorColor", "Separator.separatorColor"], 0x33353B);
            return div()
                .id(("tree-row", index))
                .relative()
                .h(px(height))
                .w_full()
                .child(
                    div()
                        .absolute()
                        .left(px(SEPARATOR_INSET))
                        .right(px(SEPARATOR_INSET))
                        .top(px((height / 2.).floor()))
                        .h(px(1.))
                        .bg(color),
                )
                .into_any_element();
        }
        let custom_control = self.custom_controls.as_ref().and_then(|control| control(&row.id));
        let selected = self.is_highlighted(&row.id);
        let highlight = tree::selection_background(theme, focused || self.opens.is_some());
        // `DefaultTreeUI.paint`: with several rows selected, a selected row's selection joins the
        // selected rows above and below it, square on those sides.
        let several = selected && !self.also_selected.is_empty();
        let neighbour = |index: Option<usize>| index.and_then(|index| self.rows.get(index)).is_some_and(|row| self.is_selected(&row.id));
        let (joined_top, joined_bottom) = (several && neighbour(index.checked_sub(1)), several && neighbour(Some(index + 1)));
        let hovered = self.hovered.as_ref() == Some(&row.id);
        let lead = self.selected.as_ref() == Some(&row.id);
        let state = CellState {
            index,
            depth: row.depth,
            leaf: row.leaf,
            expanded: row.expanded,
            selected,
            focused,
            lead,
            speed_search: self.speed_search.shown_matcher(),
            hovered,
            row_height: height,
            x: self.renderer_x(row.depth),
        };
        let own_background = self.row_background.as_ref().and_then(|color| color(&row.id, cx));
        let hover_icon = self.hover_icon.is_some().then(|| {
            let background = match own_background {
                _ if selected => highlight,
                Some(color) => color,
                None => crate::current_theme::tool_window::background(theme),
            };
            self.render_hover_icon(&row, &state, background, cx)
        });
        // `DefaultTreeUI.getBackground`: the selection, or the hover where the tree paints it.
        let background = if selected {
            Some(highlight)
        } else if (hovered || self.menu_row.as_ref() == Some(&row.id)) && self.hover_painting {
            Some(tree::hover_background(theme))
        } else {
            None
        };
        let renderer_x = self.renderer_x(row.depth);
        // `RenderingHelper`: the selection is laid against the visible part of the tree, and reaches past it to the renderer's
        // end (`isShrinkingSelectionDisabled`).
        // The row with a hint isn't shrunk (`isRendererShrinkingDisabled`).
        let has_hint = self.expandable.expanded() == Some(&row.id);
        let unshrunk = self.shrinks && has_hint;
        let view = match self.view_right.filter(|_| unshrunk) {
            Some(right) => Some((0., f32::from(right - self.origin.x))),
            None => self.view_bounds(),
        };
        let editing = self.editing.as_ref().filter(|editing| editing.id == row.id);
        let reaches = background.is_some() && (has_hint || !self.shrinks_selection);
        let renderer_right = self.cell_width.as_ref().filter(|_| reaches).map_or(0., |width| {
            let width = editing.map_or_else(|| width(&row, window, cx), |editing| editing.size.width);
            layout.renderer_x(row.depth) + width + RENDERER_SELECTION_GAP
        });
        let cell_width = self.cell_width.as_ref().filter(|_| unshrunk).map(|width| width(&row, window, cx));
        let renderer = self.renderer.clone();
        let cell = match editing {
            Some(editing) => self.render_editor(editing, height, window, cx),
            None => renderer(&row, state, window, cx)(window, cx),
        };
        let ring = self.lead_ring(&row.id, focused, window, cx);
        let row_element = self.draggable(&row.id, false, div().id(("tree-row", index)), window, cx);
        let cell_element = self.draggable(&row.id, true, div().id(("tree-cell", index)), window, cx);
        let theme = cx.theme();
        let radius = tree::selection_radius(theme);
        let hover_id = row.id.clone();
        let chevron_id = row.id.clone();
        row_element
            .when(self.dragging.is_some(), |row_element| {
                let released = row.id.clone();
                row_element.on_mouse_up(
                    MouseButton::Left,
                    cx.listener(move |this, _: &gpui::MouseUpEvent, _, cx| {
                        if this.pressed_among.take().is_some_and(|pressed| pressed == released) {
                            this.set_selected(Some(released.clone()), false, cx);
                        }
                    }),
                )
            })
            .relative()
            .h(px(height))
            .w_full()
            .when_some(self.widest, |row, (_, width)| row.min_w(px(width)))
            .when_some(own_background, |row, color| row.bg(color))
            .when_some(background, |row_element, background| match self.style {
                // The rounded selection from the tree's sides less the offset, or from the control or
                // renderer where that starts further left (`left = min(x + offset, insets.left +
                // control or renderer offset)`).
                TreeStyle::Default => {
                    let start = if row.leaf || row.depth == 0 { layout.renderer_x(row.depth) } else { layout.control_x(row.depth) };
                    let selection = div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .when(!joined_top, |d| d.rounded_tl(radius).rounded_tr(radius))
                        .when(!joined_bottom, |d| d.rounded_bl(radius).rounded_br(radius))
                        .bg(background);
                    let left = (view.map_or(0., |(x, _)| x) + HORIZONTAL_SELECTION_OFFSET).min(start);
                    let selection = selection.left(px(left)).min_w(px((renderer_right - left).max(0.)));
                    row_element.child(match view {
                        Some((x, width)) => selection.w(px(x + width - HORIZONTAL_SELECTION_OFFSET - left)),
                        // The rows are as wide as the view.
                        None => selection.right(px(HORIZONTAL_SELECTION_OFFSET)),
                    })
                }
                TreeStyle::Wide => row_element.bg(background),
            })
            // ClassicPainter.paint and paintLine: full lines under ancestors
            // and a short continuation under an expanded control.
            .when(self.style == TreeStyle::Default && self.appearance.guides, |element| {
                let color = theme.color_or("Tree.hash", if theme.is_dark() { 0x505355 } else { 0xE6E6E6 });
                let pixel = 1. / window.scale_factor();
                let half = CONTROL_WIDTH as f32 / 2.;
                let line = |depth, length| {
                    div().absolute().bottom_0().left(px(layout.control_x(depth) + half - pixel)).h(px(length)).w(px(1.)).bg(color)
                };
                let offset = ((height - CONTROL_WIDTH as f32) / 2.).floor();
                element
                    .children((1..row.depth).map(|depth| line(depth, height)))
                    .when(row.expanded && offset > 0. && row.depth > 0, |e| e.child(line(row.depth, offset)))
            })
            // `Control.CUSTOM_CONTROL`: the row's own icon in the control's slot.
            .when_some(custom_control.clone(), |row_element, path| {
                row_element.child(
                    div()
                        .absolute()
                        .left(px(layout.control_x(row.depth.max(1))))
                        .top(px(((height as i32 - CONTROL_WIDTH) / 2) as f32))
                        .size(px(CONTROL_WIDTH as f32))
                        .child(icon(path)),
                )
            })
            .when(self.style == TreeStyle::Default && !row.leaf && row.depth > 0 && custom_control.is_none(), |row_element| {
                row_element.child(expand_control(index, &layout, &row, height).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                        if !this.enabled {
                            return;
                        }
                        cx.stop_propagation();
                        if this.opens.is_none() {
                            window.focus(&this.focus_handle, cx);
                        }
                        this.toggle(&chevron_id, cx);
                    }),
                ))
            })
            .child(
                cell_element
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(renderer_x))
                    .map(|d| match cell_width {
                        Some(width) => d.w(px(width)),
                        None => d.right_0(),
                    })
                    .child(cell),
            )
            .children(hover_icon.flatten())
            .children(ring)
            // Where the key row is, for its hint.
            .children(self.expandable.bounds_recorder(&row.id))
            // The tree's hover is the mouse's (`TreeHoverListener`): a key press leaves it.
            .hover_listener_mode(gpui::HoverListenerMode::InputModalityIndependent)
            // `handleMouseEvent` on each move: a key the hint dropped comes back.
            .on_mouse_move({
                let id = hover_id.clone();
                cx.listener(move |this, event: &gpui::MouseMoveEvent, window, cx| {
                    let focused = this.focus_handle.is_focused(window);
                    // `setHoverData`: over the row's button the hints are off.
                    let on_button = this.hover_icon.as_ref().is_some_and(|icon| {
                        let start = this.view_right.map(|right| right - px(this.hover_icon_width(cx)));
                        start.is_some_and(|start| event.position.x >= start) && icon(&id, cx).is_some()
                    });
                    let key = (!on_button).then(|| id.clone());
                    this.expandable.mouse_key(key, focused, |this| &mut this.expandable, Self::expanded_details, window, cx);
                })
            })
            .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                // A popup's selection follows the mouse.
                if *hovered && this.popup && this.selected.as_ref() != Some(&hover_id) {
                    this.select(Some(hover_id.clone()), cx);
                }
                let before = this.hovered.clone();
                if *hovered {
                    this.hovered = Some(hover_id.clone());
                } else if this.hovered.as_ref() == Some(&hover_id) {
                    this.hovered = None;
                }
                if this.hovered != before {
                    this.row_hovered(window, cx);
                }
                cx.notify();
            }))
            .when(self.actionable(&row) && !self.popup, |d| {
                d.on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                    if event.click_count() == 1
                        && let Some(row) = this.rows.get(index)
                    {
                        cx.emit(AutoScrollToSource { id: row.id.clone(), clicked: true });
                    }
                }))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| this.mouse_down(index, event, window, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseUpEvent, window, cx| this.mouse_up(index, event, window, cx)),
            )
            .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _, _, cx| this.middle_mouse_down(index, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.right_mouse_down(Some(index), event.position, window, cx)
                }),
            )
            .into_any_element()
    }
}

/// Adds the nodes that `id` is in to `found`; whether it is there.
fn ancestors<T: Clone + PartialEq>(nodes: &[TreeNode<T>], id: &T, found: &mut Vec<T>) -> bool {
    nodes.iter().any(|node| {
        let within = &node.id != id && ancestors(&node.children, id, found);
        if within {
            found.push(node.id.clone());
        }
        within || &node.id == id
    })
}

/// The nodes above `id`, from the top.
pub(crate) fn path_to<T: Clone + PartialEq>(nodes: &[TreeNode<T>], id: &T, path: &mut Vec<T>) -> bool {
    for node in nodes {
        if &node.id == id {
            return true;
        }
        path.push(node.id.clone());
        if path_to(&node.children, id, path) {
            return true;
        }
        path.pop();
    }
    false
}

/// The nodes, with what is below them, that changed places with others below the same one, from `old` to `new`:
/// `AsyncTreeModel` takes those out and puts them in again (`getIntersection` has the ones that stay).
fn moved_nodes<T: TreeId>(old: &[TreeNode<T>], new: &[TreeNode<T>], moved: &mut HashSet<T>) {
    /// Those of `nodes` that come one after the other among the `others` too (`getIntersectionCount`).
    fn in_order<'a, T: TreeId>(nodes: &'a [TreeNode<T>], others: &[TreeNode<T>]) -> HashSet<&'a T> {
        let places: std::collections::HashMap<_, _> = others.iter().enumerate().map(|(index, node)| (&node.id, index)).collect();
        let (mut next, mut found) = (0, HashSet::new());
        for node in nodes {
            if let Some(&place) = places.get(&node.id).filter(|place| **place >= next) {
                next = place + 1;
                found.insert(&node.id);
            }
        }
        found
    }
    fn take<T: TreeId>(node: &TreeNode<T>, moved: &mut HashSet<T>) {
        moved.insert(node.id.clone());
        node.children.iter().for_each(|child| take(child, moved));
    }
    let (by_new, by_old) = (in_order(new, old), in_order(old, new));
    let stay = if by_new.len() > by_old.len() { by_new } else { by_old };
    let left: std::collections::HashMap<_, _> = new.iter().map(|node| (&node.id, node)).collect();
    for node in old {
        match left.get(&node.id) {
            Some(now) if stay.contains(&node.id) => moved_nodes(&node.children, &now.children, moved),
            Some(_) => take(node, moved),
            None => {}
        }
    }
}

fn contains<T: PartialEq>(nodes: &[TreeNode<T>], id: &T) -> bool {
    find(nodes, id).is_some()
}

pub(crate) fn find<'a, T: PartialEq>(nodes: &'a [TreeNode<T>], id: &T) -> Option<&'a TreeNode<T>> {
    nodes.iter().find_map(|node| if &node.id == id { Some(node) } else { find(&node.children, id) })
}

impl<T: TreeId> Render for Tree<T> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::size_aware(cx.processor(|this, size: gpui::Size<Pixels>, window, cx| this.render_at_size(size.map(f32::from), window, cx)))
    }
}

impl<T: TreeId> Tree<T> {
    fn render_at_size(&mut self, size: gpui::Size<f32>, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<T> {
        self.expandable_track(window, cx);
        let focused = if self.selection_always_focused {
            true
        } else if self.always_focused {
            crate::popup_window::is_active(window, cx)
        } else {
            crate::popup_window::contains_focus(&self.focus_handle, window, cx) && !self.is_editor_focused(window, cx)
        };
        let has_keys = !self.is_editor_focused(window, cx);
        self.update_error_stripes(cx);
        let mut key_context = gpui::KeyContext::parse(KEY_CONTEXT).unwrap_or_default();
        if self.error_stripes.is_some() {
            key_context.add(ERROR_STRIPES_KEY_CONTEXT);
        }
        let theme = cx.theme();
        let foreground = tree::foreground(theme);
        let appearance = cx.try_global::<TreeAppearance>().copied().unwrap_or_default();
        if self.appearance != appearance {
            self.appearance = appearance;
        }
        let layout = self.layout();
        // Opaque scroll bars take their room from the viewport (`JBScrollPane.Layout`).
        let bar_room = if self.scrollbar.read(cx).takes_space(cx) { scrollbar::THICKNESS } else { px(0.) };
        self.measure_rows(size.width - f32::from(bar_room), window, cx);
        // The scroll pane: the range the list laid out, for the overlay scroll bar.
        let range = self.scrollbar.read(cx).range();
        let horizontal_range = self.horizontal_scrollbar.read(cx).range();
        let is_adjusting = self.is_adjusting(cx) && self.widest.is_some_and(|(index, _)| index < self.rows.len());
        if !is_adjusting {
            self.widest = self.widest_row(window, cx);
        }
        self.measured_view = self.view();
        let widest = self.widest;
        let content_width = widest.map(|(_, width)| width);
        let handle = self.scroll_handle.clone();
        let scrollbar = self.scrollbar.clone();
        let horizontal_scrollbar = self.horizontal_scrollbar.clone();
        let header = self.header.clone();
        self.covered_top = header.as_ref().and_then(|header| header(self, window, cx)).map_or(0., |(height, _)| height);
        let edges = self.edges.as_ref().map(|edges| {
            let tree = cx.weak_entity();
            let header = move |window: &mut Window, cx: &mut App| {
                let header = header?;
                tree.update(cx, |tree, cx| header(tree, window, cx)).ok()?
            };
            edges(cx).with_header(&handle.0.borrow().base_handle, header)
        });
        let horizontal_room = if self.horizontal_scrollbar.read(cx).takes_space(cx) { scrollbar::THICKNESS } else { px(0.) };
        let shows = |bar: &Entity<Scrollbar>| {
            let range = bar.read(cx).range().get();
            range.content > range.viewport
        };
        let vertical_shows = shows(&self.scrollbar);
        // `JBViewport.ViewBorder`: the room under a horizontal scroll bar that lies over the rows.
        let room_under_bar = move |shows: bool| if shows && horizontal_room <= px(0.) { scrollbar::THICKNESS } else { px(0.) };
        let under_bar = room_under_bar(self.view_bounds().is_some());
        let empty = self.rows.is_empty();
        let this = cx.weak_entity();
        // A tree with a speed search takes typed text and input methods' text while it has the focus.
        let input_entity = self.can_search().then(|| cx.entity());
        let input_focus = self.focus_handle.clone();
        let status = match (&self.empty_lines, &self.empty_text) {
            _ if !empty => None,
            (Some(lines), _) => Some(crate::status_text::status_lines(lines(cx), size, true, window, cx)),
            (None, text) => text.clone().map(|text| crate::status_text::status_text(text, size, true, window, cx)),
        };
        // `updateSelection`: the root, which doesn't show, is what it finds when nothing matches.
        if self.best_match.is_some()
            && let Some(popup) = self.speed_search.popup_mut()
        {
            popup.set_error(false);
        }
        let search_popup = self.render_search_popup(self.search_origin.unwrap_or(self.origin), window, cx);
        let tooltip = self.row_tooltip(cx);
        let pointing = tooltip.is_some().then(|| cx.weak_entity());
        let tree = div()
            .id("tree")
            .when(has_keys, |tree| Self::with_copy_keys(Self::with_speed_search_keys(tree, cx).key_context(key_context), cx))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .children(search_popup)
            .when(self.enabled, |tree| tree.track_focus(&self.focus_handle))
            .when(self.opens.is_some(), |tree| tree.on_any_mouse_down(|_, window, _| window.prevent_default()))
            .map(|tree| self.droppable(tree, cx))
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_previous))
            .on_action(cx.listener(Self::select_first))
            .on_action(cx.listener(Self::select_last))
            .on_action(cx.listener(Self::page_up))
            .on_action(cx.listener(Self::page_down))
            .on_action(cx.listener(Self::perform_action))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::expand_selected))
            .on_action(cx.listener(Self::collapse_selected))
            .on_action(cx.listener(Self::activate_selected))
            .on_mouse_move(move |_, _, cx| {
                scrollbar.update(cx, |bar, cx| bar.pane_mouse_moved(cx));
                horizontal_scrollbar.update(cx, |bar, cx| bar.pane_mouse_moved(cx));
            })
            // `BasicTreeUI.Handler.mousePressed`: a press anywhere but in the field ends the editing.
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, _, cx| this.interrupt_editing(cx)))
            // A right click below the rows.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| this.right_mouse_down(None, event.position, window, cx)),
            )
            .text_color(foreground)
            .child(
                uniform_list(
                    "tree-rows",
                    self.rows.len(),
                    cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                        range.map(|index| this.render_row(index, focused, window, cx)).collect::<Vec<_>>()
                    }),
                )
                .with_ends(self.row_heights.as_ref().map(|heights| heights.ends.clone()))
                .track_scroll(&self.scroll_handle)
                .with_covered_top(px(self.covered_top))
                .when_some(widest, |list, (index, _)| {
                    list.with_horizontal_sizing_behavior(gpui::ListHorizontalSizingBehavior::Unconstrained)
                        .with_width_from_item(Some(index))
                })
                .pt(px(layout.inset_top))
                .pb(px(layout.inset_bottom + layout.additional_height(size.height)) + under_bar)
                // An opaque scroll bar takes its width from the viewport, which clips the rows
                // (`JBScrollPane.Layout`): a margin, as padding would still show rows under it.
                .mr(bar_room)
                .flex_1()
                .min_h_0(),
            )
            // An opaque horizontal bar's room below the rows.
            .child(div().flex_none().h(horizontal_room))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        this.update(cx, |tree, cx| {
                            tree.origin = bounds.origin;
                            let was_shown = tree.view_height > 0.;
                            tree.view_height = f32::from(bounds.size.height);
                            // The width goes by the rows in view: scrolled or resized, they may be others.
                            if !is_adjusting && tree.widest.is_some() && tree.view() != tree.measured_view {
                                cx.notify();
                            }
                            if tree.view_height > 0.
                                && let Some(index) = tree.center_row.take()
                            {
                                tree.show_centered(index);
                                cx.notify();
                            }
                            if tree.view_height > 0.
                                && let Some((index, centered)) = tree.visible_row.take()
                            {
                                if !was_shown {
                                    tree.scroll_before_shown(index, centered);
                                }
                                let view = gpui::size(bounds.size.width - bar_room, bounds.size.height - horizontal_room);
                                let room = room_under_bar(content_width.is_some_and(|width| px(width) > view.width));
                                tree.scroll_to_visible((index, centered), view, f32::from(room), window, cx);
                                // The rows get that room with the next frame, as they may from others coming into view, which
                                // `TreeUtil.scrollToVisible` follows by scrolling again 5 ms later.
                                let others = !tree.scrolled_again && tree.widest.is_some() && tree.view() != tree.measured_view;
                                tree.scrolled_again = others;
                                tree.visible_row = (room != under_bar || others).then_some((index, centered));
                                if tree.visible_row.is_none() && std::mem::take(&mut tree.menu_waits) {
                                    cx.defer_in(window, |tree, window, cx| {
                                        if let (Some(row), Some(place)) = (tree.popup_row(), tree.popup_location()) {
                                            tree.right_mouse_down(Some(row), place, window, cx);
                                        }
                                    });
                                }
                                cx.notify();
                            }
                            tree.view_right = Some(bounds.right() - bar_room);
                        })
                        .ok();
                    },
                    move |bounds, _, window, cx| {
                        if let Some(entity) = &input_entity {
                            crate::ide_scale::handle_input(window, &input_focus, SpeedSearchInput(entity.clone()), cx);
                        }
                        let base = handle.0.borrow().base_handle.clone();
                        let viewport = bounds.size.height - horizontal_room;
                        range.set(ScrollRange { content: viewport + base.max_offset().y, viewport, offset: -base.offset().y });
                        let viewport = bounds.size.width - bar_room;
                        let content = content_width.map_or(viewport, |width| viewport.max(px(width)));
                        horizontal_range.set(ScrollRange { content, viewport, offset: -base.offset().x });
                        if let Some(tree) = pointing {
                            window.on_mouse_event(move |event: &gpui::MouseMoveEvent, phase, window, cx| {
                                if phase.capture() {
                                    let at = |tree: &mut Self, cx: &mut Context<Self>| {
                                        tree.pointed = tree.row_at_location(event.position, window, cx).map(|row| row.id.clone());
                                    };
                                    tree.update(cx, at).ok();
                                }
                            });
                        }
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .children(edges)
            // `StatusText`, over the empty tree.
            .children(status)
            .children(
                self.busy_icon.with_tooltip(
                    "tree-busy",
                    ActionTexts::message("messages.IdeBundle", "tooltip.text.update.is.in.progress.click.to.cancel", &[], cx)
                        .unwrap_or_default(),
                    bar_room,
                ),
            )
            .children(self.drop_outline(cx))
            // While both bars show, the horizontal one leaves the corner to the vertical one, which only stops above it if that
            // takes its room from the rows (`JBScrollPane.Layout`: `overlapWidth`, but no `overlapHeight`).
            .child(scrollbar::overlay(&self.scrollbar, Axis::Vertical, false).bottom(horizontal_room))
            .child(scrollbar::overlay(&self.horizontal_scrollbar, Axis::Horizontal, vertical_shows));
        tooltip.into_iter().fold(tree, |tree, tooltip| tooltip.install_on(tree, "tree-tooltip", window, cx))
    }
}

/// `BasicTreeUI`'s transfer handler.
/// `Tree.getPathForRow`: the nodes from the top one down to a row's.
pub(crate) fn row_path<T: Clone>(rows: &[TreeRow<T>], index: usize) -> Vec<T> {
    let mut depth = usize::MAX;
    let mut path = Vec::new();
    for row in rows[..=index].iter().rev() {
        if row.depth < depth {
            depth = row.depth;
            path.push(row.id.clone());
        }
    }
    path.reverse();
    path
}

impl<T: TreeId> CopiesRows for Tree<T> {
    fn copied_rows(&self, cx: &App) -> Vec<String> {
        let selected = self.rows.iter().enumerate().filter(|(_, row)| self.is_selected(&row.id));
        match (&self.copied_text, &self.search_text) {
            (Some(text), _) => selected.map(|(index, _)| text(&row_path(&self.rows, index), cx)).filter(|text| !text.is_empty()).collect(),
            (None, Some(text)) => selected.map(|(_, row)| text(&row.id, cx)).collect(),
            (None, None) => Vec::new(),
        }
    }
}

impl<T: TreeId> SpeedSearchHost for Tree<T> {
    fn speed_search(&mut self) -> &mut SpeedSearch {
        &mut self.speed_search
    }

    fn can_search(&self) -> bool {
        self.search_text.is_some() && !self.searched_from_field
    }

    fn element_count(&self) -> usize {
        if self.search_expands { self.all_nodes.len() } else { self.rows.len() }
    }

    fn element_text(&self, index: usize, cx: &App) -> Option<String> {
        self.search_text.as_ref().map(|text| text(self.search_id(index), cx))
    }

    fn find_element(&mut self, pattern: &str, cx: &App) -> Option<usize> {
        let (Some(pick), Some(text)) = (self.best_match.clone(), self.search_text.clone()) else {
            return self.find_element_in_order(pattern, cx);
        };
        let mut ids = Vec::new();
        all_ids(&self.roots, &mut ids);
        let matcher = self.speed_search.matcher(pattern.trim());
        let weights: Vec<_> = ids.iter().map(|id| matcher.matching_degree(&text(id, cx))).collect();
        let most = weights.iter().max()?;
        let best: Vec<T> = ids.into_iter().zip(&weights).filter(|(_, weight)| *weight == most).map(|(id, _)| id).collect();
        let id = best.get(pick(&best))?;
        let mut above = Vec::new();
        ancestors(&self.roots, id, &mut above);
        self.expanded.extend(above);
        self.rebuild_rows();
        self.rows.iter().position(|row| &row.id == id)
    }

    /// `TreeSpeedSearch.getSelectedIndex`: the first selected row (`getSelectionRows()[0]`), or the selected path's place
    /// among all.
    fn selected_element(&self) -> Option<usize> {
        if self.search_expands {
            return self.all_nodes.iter().position(|id| self.is_selected(id));
        }
        self.rows.iter().position(|row| self.is_selected(&row.id))
    }

    /// `TreeSpeedSearch.selectElement` (`TreeUtil.selectPath`): the row alone selected, centered
    /// in the view unless it already shows.
    fn select_element(&mut self, index: usize, cx: &mut Context<Self>) {
        let id = self.search_id(index).clone();
        let index = if self.search_expands {
            let mut above = Vec::new();
            ancestors(&self.roots, &id, &mut above);
            self.expanded.extend(above);
            self.rebuild_rows();
            self.rows.iter().position(|row| row.id == id).unwrap_or_default()
        } else {
            index
        };
        let shows = self.row_shows(index);
        // One that is selected already leaves the others selected.
        if !self.is_selected(&id) {
            self.set_selected(Some(id), false, cx);
        }
        if !shows {
            self.scroll_handle.scroll_to_item(index, ScrollStrategy::Center);
        }
    }
}

/// The nodes from the top down, with those that don't show.
pub(crate) fn all_ids<T: Clone>(nodes: &[TreeNode<T>], ids: &mut Vec<T>) {
    for node in nodes {
        ids.push(node.id.clone());
        all_ids(&node.children, ids);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn arrows_stop_at_leaves_only_where_asked(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let tree = cx.new(|cx| {
            let (leaf, branch) = (TreeNode::leaf, TreeNode::branch);
            let mut tree = Tree::new(TreeLayout::from_theme(cx), |_, _, _, _| paint_nothing(), cx).popup(true);
            tree.set_separators(|id| *id == "--");
            let local = branch("local", vec![leaf("main"), branch("feature", vec![leaf("one"), leaf("two")])]);
            tree.set_roots(vec![leaf("update"), leaf("--"), local, branch("remote", vec![leaf("origin/main")])], cx);
            tree.set_expanded("local", true, cx);
            tree.select(Some("main"), cx);
            tree
        });
        let walk = |steps: &str, cx: &mut gpui::TestAppContext| {
            tree.update(cx, |tree, cx| {
                let mut stops = Vec::new();
                for step in steps.chars() {
                    match step {
                        'd' | 'u' => tree.press_arrow(step == 'd', cx),
                        _ => _ = tree.go_to_last_leaf(step == 'e', cx),
                    }
                    stops.push(tree.selected().copied().unwrap_or_default());
                }
                stops.join(" ")
            })
        };
        assert_eq!(walk("ddduu", cx), "feature remote remote feature main");
        // An action isn't a leaf for them.
        tree.update(cx, |tree, _| tree.set_stops_at_leaves(Some(Rc::new(|id| *id != "update"))));
        // Collapsed groups open for them.
        assert_eq!(walk("ddddhde", cx), "one two origin/main origin/main update main origin/main");
        // Above the first leaf is no other, so up goes on as usual.
        assert_eq!(walk("uuuuu", cx), "two one main local update");
        tree.update(cx, |tree, _| assert!(tree.is_expanded(&"feature") && tree.is_expanded(&"remote")));
    }

    /// What the reference's tree did when `src` collapsed and expanded again, by the rows selected before.
    #[gpui::test]
    fn marks_in_the_scroll_bar_lead_to_their_rows(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let wrong = Rc::new(std::cell::RefCell::new(vec!["src", "7", "15"]));
        let marked = wrong.clone();
        let (tree, mut cx) = cx.add_window_view(|_, cx| {
            let mut tree = Tree::new(TreeLayout::from_theme(cx), |_, _, _, _| paint_nothing(), cx);
            let names = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16", "17", "18"];
            let mut roots = vec![TreeNode::branch("src", names[..10].iter().map(|&name| TreeNode::leaf(name)).collect())];
            roots.extend(names[10..].iter().map(|&name| TreeNode::leaf(name)));
            tree.set_roots(roots, cx);
            tree.set_error_stripes(
                move |id, expanded, _| {
                    let shows = marked.borrow().contains(id) && !(expanded && *id == "src");
                    shows.then_some(ErrorStripe::new(jolt_theme::Color::from_rgb(0xFF0000), 1))
                },
                cx,
            );
            tree
        });
        let cx = &mut cx;
        cx.simulate_resize(gpui::size(px(200.), px(100.)));
        cx.run_until_parked();
        // Ten rows with 10 pixels of the bar each: `src` and 15 have a mark.
        let click = |y: f32, cx: &mut gpui::VisualTestContext| {
            cx.simulate_click(point(px(195.), px(y)), gpui::Modifiers::default());
            cx.run_until_parked();
            tree.read_with(cx, |tree, _| tree.selected().copied())
        };
        assert_eq!((click(4., cx), click(64., cx)), (Some("src"), Some("15")));
        let step = |forward: bool, cx: &mut gpui::VisualTestContext| {
            tree.update(cx, |tree, cx| tree.select_error_stripe(forward, cx));
            tree.read_with(cx, |tree, _| tree.selected().copied().unwrap_or_default())
        };
        assert_eq!([step(true, cx), step(true, cx), step(false, cx)], ["src", "15", "src"]);
        // An open folder leaves the mark to what is in it.
        tree.update(cx, |tree, cx| tree.set_expanded("src", true, cx));
        cx.run_until_parked();
        assert_eq!([step(true, cx), step(true, cx), step(true, cx)], ["7", "15", "7"]);
        wrong.borrow_mut().retain(|id| *id != "7");
        tree.update(cx, |tree, cx| tree.error_stripes_changed(cx));
        cx.run_until_parked();
        assert_eq!([step(true, cx), step(true, cx)], ["15", "15"]);
    }

    /// The rows and scroll positions that the same clicks lead to in the reference.
    #[gpui::test]
    fn clicks_on_marks_scroll_to_their_rows(cx: &mut gpui::TestAppContext) {
        use crate::scrollbar::Style;
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        // Beside the marks, a bar that doesn't show leaves a click to the row under it, and one that does turns a page.
        for (style, wanted) in [
            (Style::Overlay, [(3, 0.), (13, 198.), (12, 198.), (15, 198.), (3, 28.)]),
            (Style::Legacy, [(3, 0.), (13, 198.), (13, 388.), (13, 562.), (3, 28.)]),
        ] {
            cx.update(|cx| crate::scrollbar::fix_style(style, cx));
            let (tree, mut cx) = cx.add_window_view(|_, cx| {
                let mut tree = Tree::new(TreeLayout::from_theme(cx), |_, _, _, _| paint_nothing(), cx);
                tree.set_roots((0..30).map(TreeNode::leaf).collect(), cx);
                let red = ErrorStripe::new(jolt_theme::Color::from_rgb(0xFF0000), 1);
                tree.set_error_stripes(move |id, _, _| [3, 12, 13, 21].contains(id).then_some(red), cx);
                tree
            });
            let cx = &mut cx;
            cx.simulate_resize(gpui::size(px(240.), px(190.)));
            cx.run_until_parked();
            // Until the thumb that shows at first is gone, a press on the bar is the bar's.
            cx.advance_clock(std::time::Duration::from_secs(3));
            cx.run_until_parked();
            let led = [21., 81., 100., 187., 21.].map(|y| {
                cx.simulate_click(point(px(231.), px(y)), gpui::Modifiers::default());
                cx.run_until_parked_with_frame();
                tree.read_with(cx, |tree, _| {
                    let offset = tree.scroll_handle.0.borrow().base_handle.offset();
                    (tree.selected().copied().unwrap_or(99), -f32::from(offset.y))
                })
            });
            assert_eq!(led, wanted, "{style:?}");
        }
    }

    #[gpui::test]
    fn collapsing_takes_what_is_under_it(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        for (selected, collapsed, lead) in [
            (vec!["folding.rs"], "[src] docs Cargo.toml", "src"),
            (vec!["caret.rs", "folding.rs"], "[src] docs Cargo.toml", "src"),
            (vec!["folding.rs", "Cargo.toml"], "[src] docs [Cargo.toml]", "src"),
            (vec!["Cargo.toml", "folding.rs"], "[src] docs [Cargo.toml]", "src"),
            (vec!["src", "folding.rs"], "[src] docs Cargo.toml", "src"),
            (vec!["Cargo.toml"], "src docs [Cargo.toml]", "Cargo.toml"),
        ] {
            let tree = cx.new(|cx| {
                let (leaf, branch) = (TreeNode::leaf, TreeNode::branch);
                let source = branch("src", vec![branch("editor", vec![leaf("caret.rs"), leaf("folding.rs")]), leaf("main.rs")]);
                let mut tree = Tree::new(TreeLayout::from_theme(cx), |_, _, _, _| paint_nothing(), cx);
                tree.set_roots(vec![source, branch("docs", vec![leaf("features.md")]), leaf("Cargo.toml")], cx);
                tree.set_expanded("src", true, cx);
                tree.set_expanded("editor", true, cx);
                tree.select_many(selected, cx);
                tree
            });
            let state = |tree: &Tree<&'static str>| {
                let row = |row: &TreeRow<&'static str>| if tree.is_selected(&row.id) { format!("[{}]", row.id) } else { row.id.to_owned() };
                tree.rows().iter().map(row).collect::<Vec<_>>().join(" ")
            };
            tree.update(cx, |tree, cx| {
                tree.set_expanded("src", false, cx);
                assert_eq!((state(tree).as_str(), tree.selected()), (collapsed, Some(&lead)));
                tree.set_expanded("src", true, cx);
                assert!(!tree.is_expanded(&"editor"));
            });
        }
    }

    /// The key hides what is under the pointer, until files come over the window.
    #[gpui::test]
    fn files_can_be_dropped_after_a_key(cx: &mut gpui::TestAppContext) {
        let (tree, mut cx) = rows(true, cx);
        let cx = &mut cx;
        tree.update(cx, |tree, _| tree.set_dragging(Dragging::new(|_, _| true, |_, _, _| true).with_files(|_| None)));
        let dropped = Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = dropped.clone();
        let _subscription = cx.update(|_, cx| {
            cx.subscribe(&tree, move |_, drop: &FilesDrop<usize>, _| seen.borrow_mut().push((drop.paths.clone(), drop.target)))
        });
        cx.run_until_parked_with_frame();
        let (origin, layout) = tree.read_with(cx, |tree, _| (tree.viewport().origin, tree.layout()));
        let position = origin + gpui::point(px(60.), px(layout.inset_top + 2.5 * layout.row_height));
        let files = vec![jolt_util::machine_path::MachinePathBuf::from("a.txt")];
        cx.simulate_keystrokes("a");
        cx.simulate_event(gpui::FileDropEvent::Entered { position, paths: gpui::ExternalPaths(["a.txt".into()].into_iter().collect()) });
        cx.run_until_parked_with_frame();
        cx.simulate_event(gpui::FileDropEvent::Submit { position });
        cx.run_until_parked_with_frame();
        assert_eq!(*dropped.borrow(), [(files, 2)]);
    }

    #[gpui::test]
    fn a_dragged_row_goes_into_and_beside_others(cx: &mut gpui::TestAppContext) {
        use crate::{DropPlace, RowDrops};
        let (tree, mut cx) = rows(true, cx);
        let cx = &mut cx;
        // Into the third row, and not beside the first.
        tree.update(cx, |tree, _| tree.set_dragging(Dragging::rows(RowDrops::new(|_, &other, _| other == 2, |_, &other, _, _| other > 0))));
        let dropped = Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = dropped.clone();
        let _subscription = cx.update(|_, cx| {
            cx.subscribe(&tree, move |_, drop: &TreeDrop<usize>, _| seen.borrow_mut().push((drop.sources.clone(), drop.target, drop.place)))
        });
        cx.run_until_parked_with_frame();
        let (origin, layout) = tree.read_with(cx, |tree, _| (tree.viewport().origin, tree.layout()));
        let at = |row: f32| origin + gpui::point(px(60.), px(layout.inset_top + row * layout.row_height));
        let drag = |row: f32, cx: &mut gpui::VisualTestContext| {
            cx.simulate_mouse_move(at(row), gpui::MouseButton::Left, gpui::Modifiers::none());
            cx.run_until_parked_with_frame();
            tree.read_with(cx, |tree, cx| (tree.drag_over.target(), tree.drop_outline(cx).is_some()))
        };
        let drop_at = |row: f32, cx: &mut gpui::VisualTestContext| {
            cx.simulate_mouse_up(at(row), gpui::MouseButton::Left, gpui::Modifiers::none());
            cx.run_until_parked_with_frame();
        };
        cx.simulate_mouse_down(at(4.5), gpui::MouseButton::Left, gpui::Modifiers::none());
        drag(4.2, cx);
        assert_eq!(drag(2.9, cx), (Some((2, DropPlace::On)), true));
        assert_eq!(drag(0.5, cx), (None, false));
        assert_eq!(drag(3.1, cx), (Some((3, DropPlace::Above)), true));
        assert_eq!(drag(4.1, cx), (Some((4, DropPlace::Above)), false), "a row has no mark over itself");
        drop_at(4.1, cx);
        assert_eq!(dropped.borrow().len(), 0, "and doesn't go there");
        cx.simulate_mouse_down(at(4.5), gpui::MouseButton::Left, gpui::Modifiers::none());
        drag(4.2, cx);
        drag(5.9, cx);
        drop_at(5.9, cx);
        assert_eq!(*dropped.borrow(), [(vec![4], 5, DropPlace::Below)]);
    }

    /// The islands' hover is translucent, and the hint has nothing behind it.
    #[gpui::test]
    fn enter_can_be_the_dialogs(cx: &mut gpui::TestAppContext) {
        struct Around(Entity<Tree<&'static str>>, usize);
        impl Render for Around {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let confirm = cx.listener(|this, _: &crate::dialog::ConfirmDialog, _, _| this.1 += 1);
                div().size(px(200.)).on_action(confirm).child(self.0.clone())
            }
        }
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            bind_keys(cx);
        });
        let (around, mut cx) = cx.add_window_view(|_, cx| {
            let tree = cx.new(|cx| {
                let mut tree = Tree::new(TreeLayout::from_theme(cx), |_, _, _, _| paint_nothing(), cx);
                tree.set_roots(vec![TreeNode::branch("src", vec![TreeNode::leaf("main.rs")])], cx);
                tree.select(Some("src"), cx);
                tree
            });
            Around(tree, 0)
        });
        let cx = &mut cx;
        let tree = around.read_with(cx, |around, _| around.0.clone());
        cx.run_until_parked_with_frame();
        let focus = tree.read_with(cx, |tree, _| tree.focus_handle.clone());
        cx.update(|window, cx| window.focus(&focus, cx));
        let press = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked_with_frame();
            cx.simulate_keystrokes("enter");
            (tree.read_with(cx, |tree, _| tree.rows.len()), around.read_with(cx, |around, _| around.1))
        };
        assert_eq!(press(cx), (2, 0), "it unfolds the node");
        tree.update(cx, |tree, _| tree.leave_enter_to_dialog());
        assert_eq!(press(cx), (2, 1), "it presses the dialog's button");
    }

    #[gpui::test]
    fn a_hovered_rows_hint_is_opaque(cx: &mut gpui::TestAppContext) {
        for theme in ["Islands Dark", "Islands Light"] {
            let (tree, mut cx) = rows(false, cx);
            cx.update(|_, cx| crate::init(theme, cx).expect("the theme"));
            tree.update_in(&mut cx, |tree, window, cx| {
                tree.hover_painting = true;
                tree.set_cell_width(|_, _, _| 5000.);
                tree.view_right = Some(px(100.));
                tree.hovered = Some(1);
                let bounds = gpui::Bounds::new(gpui::point(px(0.), px(24.)), gpui::size(px(100.), px(24.)));
                let hint = tree.expanded_details(&1, bounds, window, cx).expect("a cut-off row has a hint");
                assert!(tree::hover_background(cx.theme()).a < 1.);
                assert_eq!(hint.background.a, 1.);
                tree.expandable_enabled = false;
                assert!(tree.expanded_details(&1, bounds, window, cx).is_none());
            });
        }
    }

    /// Nine rows in a window.
    fn rows(several: bool, cx: &mut gpui::TestAppContext) -> (Entity<Tree<usize>>, gpui::VisualTestContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            bind_keys(cx);
        });
        let (tree, cx) = cx.add_window_view(|window, cx| {
            let mut tree = Tree::new(TreeLayout::from_theme(cx), |_, _, _, _| paint_nothing(), cx);
            tree.set_roots((0..9).map(TreeNode::leaf).collect(), cx);
            tree.set_multiple_selection(several);
            window.focus(&tree.focus_handle(cx), cx);
            tree
        });
        cx.run_until_parked_with_frame();
        (tree, cx)
    }

    /// `Tree.setHorizontalAutoScrollingEnabled`, also for a row selected before the tree shows.
    #[gpui::test]
    fn a_tree_stays_sideways_at_a_deep_row(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        for (sideways, moved) in [(true, true), (false, false)] {
            let (tree, cx) = cx.add_window_view(|_, cx| {
                let mut tree = Tree::new(TreeLayout::from_theme(cx), |_, _, _, _| paint_nothing(), cx).scrolls_sideways(sideways);
                tree.set_cell_width(|_, _, _| 5000.);
                let inner = TreeNode::branch("b", vec![TreeNode::branch("c", vec![TreeNode::leaf("d")])]);
                tree.set_roots(vec![TreeNode::branch("a", vec![inner])], cx);
                for id in ["a", "b", "c"] {
                    tree.set_expanded(id, true, cx);
                }
                tree.select_visible_path("d", cx);
                tree
            });
            cx.run_until_parked_with_frame();
            let x = tree.read_with(&cx, |tree, _| tree.scroll_handle.0.borrow().base_handle.offset().x);
            assert_eq!(x < px(0.), moved, "{sideways}: {x:?}");
        }
    }

    /// Where the reference's Settings tree scrolls by Up and Down: two more rows stay in view, and the group's name at the top
    /// takes its room.
    #[gpui::test]
    fn moving_keeps_rows_around_below_a_header(cx: &mut gpui::TestAppContext) {
        const ROW: f32 = 25.;
        let (tree, mut cx) = rows(false, cx);
        let cx = &mut cx;
        cx.simulate_resize(gpui::size(px(240.), px(573.)));
        cx.update(|_, cx| {
            tree.update(cx, |tree, cx| {
                tree.keeps_rows_around = true;
                let layout = TreeLayout { inset_top: 0., inset_bottom: 0., row_height: ROW, ..tree.layout() };
                tree.set_layout(layout, cx);
                tree.set_header(|tree, _, _| tree.is_scrolled_down().then(|| (19., gpui::Empty.into_any_element())));
                tree.set_edges(|_| GradientEdges::top(5., gpui::black()));
                tree.set_roots((0..60).map(TreeNode::leaf).collect(), cx);
                tree.select(Some(0), cx);
            })
        });
        cx.run_until_parked_with_frame();
        let mut walk = |key: &str, count: usize| -> Vec<(usize, i32)> {
            let steps = (0..count).map(|_| {
                cx.simulate_keystrokes(key);
                cx.run_until_parked_with_frame();
                tree.read_with(cx, |tree, _| {
                    let offset = tree.scroll_handle.0.borrow().base_handle.offset().y;
                    (*tree.selected().expect("a row"), -f32::from(offset) as i32)
                })
            });
            steps.collect()
        };
        let down = walk("down", 34);
        assert_eq!(down[18..23], [(19, 0), (20, 2), (21, 27), (22, 52), (23, 77)]);
        assert_eq!(down[33], (34, 352));
        let up = walk("up", 34);
        assert_eq!(up[16..18], [(17, 352), (16, 331)]);
        assert_eq!(up[20..23], [(13, 256), (12, 231), (11, 206)]);
        assert_eq!(up[29..], [(4, 31), (3, 6), (2, 0), (1, 0), (0, 0)]);
    }

    fn row_at(tree: &Entity<Tree<usize>>, row: usize, cx: &gpui::VisualTestContext) -> Point<Pixels> {
        let layout = tree.read_with(cx, |tree, _| tree.layout());
        gpui::point(px(80.), px(layout.inset_top + (row as f32 + 0.5) * layout.row_height))
    }

    #[gpui::test]
    fn a_node_is_edited_with_another_component(cx: &mut gpui::TestAppContext) {
        let (tree, mut cx) = rows(true, cx);
        let cx = &mut cx;
        let kept = std::rc::Rc::new(std::cell::Cell::new(0));
        let count = kept.clone();
        tree.update(cx, |tree, _| {
            tree.set_renderer_size(|_, _, _, _| gpui::size(50., 24.));
            tree.set_editor(move |_, _, cx| {
                let (focus, count) = (cx.focus_handle(), count.clone());
                let handle = focus.clone();
                let draw = Rc::new(move |_, _: &mut Window, _: &mut App| div().size_full().track_focus(&handle).into_any_element());
                let on_stop = Box::new(move |_: &mut App| count.set(count.get() + 1));
                Some(NodeEditor { draw, focus, wants_escape: None, size: gpui::size(90., 34.), fills_view: false, on_stop })
            });
        });
        cx.run_until_parked_with_frame();
        cx.simulate_click(row_at(&tree, 1, cx), Default::default());
        let state = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked_with_frame();
            let tree = tree.clone();
            cx.update(|window, cx| {
                let tree = tree.read(cx);
                (tree.editing().copied(), tree.row_place(1).1, tree.row_place(2).0, tree.is_editor_focused(window, cx))
            })
        };
        assert_eq!(state(cx), (None, 24., 52., false));
        // The row is as high as the component, which has the keys but for Escape.
        cx.simulate_keystrokes("f2");
        assert_eq!(state(cx), (Some(1), 34., 62., true));
        cx.simulate_keystrokes("down enter");
        assert_eq!(state(cx), (Some(1), 34., 62., true));
        cx.simulate_keystrokes("escape");
        assert_eq!((state(cx), kept.get()), ((None, 24., 52., false), 0));
        // Its owner says when it is done.
        cx.simulate_keystrokes("f2");
        tree.update(cx, |tree, cx| tree.stop_editing(cx));
        assert_eq!((state(cx), kept.get()), ((None, 24., 52., false), 1));
    }

    /// One that fills the view, with something of its own for Escape, whose changes stay when something else ends the editing.
    #[gpui::test]
    fn an_editor_can_fill_the_view(cx: &mut gpui::TestAppContext) {
        use std::cell::Cell;
        let (tree, mut cx) = rows(true, cx);
        let cx = &mut cx;
        let (kept, width, busy) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0.)), Rc::new(Cell::new(true)));
        let (count, drawn, is_busy) = (kept.clone(), width.clone(), busy.clone());
        tree.update(cx, |tree, _| {
            tree.set_keeps_interrupted(true);
            tree.set_editor(move |_, _, cx| {
                let (focus, count, drawn, is_busy) = (cx.focus_handle(), count.clone(), drawn.clone(), is_busy.clone());
                let handle = focus.clone();
                let draw = Rc::new(move |_, _: &mut Window, _: &mut App| {
                    let drawn = drawn.clone();
                    let measure = gpui::canvas(move |bounds, _, _| drawn.set(f32::from(bounds.size.width)), |_, _, _, _| {}).size_full();
                    div().size_full().track_focus(&handle).child(measure).into_any_element()
                });
                Some(NodeEditor {
                    draw,
                    focus,
                    wants_escape: Some(Rc::new(move |_| is_busy.get())),
                    size: gpui::size(10., 24.),
                    fills_view: true,
                    on_stop: Box::new(move |_: &mut App| count.set(count.get() + 1)),
                })
            });
        });
        cx.run_until_parked_with_frame();
        cx.simulate_click(row_at(&tree, 1, cx), Default::default());
        let editing = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked_with_frame();
            tree.read_with(cx, |tree, _| tree.editing().copied())
        };
        cx.simulate_keystrokes("f2");
        assert_eq!(editing(cx), Some(1));
        let (view, start) = tree.read_with(cx, |tree, _| {
            let view = tree.scroll_handle.0.borrow().last_item_size.map(|size| f32::from(size.item.width));
            (view.expect("drawn"), tree.renderer_x(tree.rows[1].depth))
        });
        assert_eq!(width.get(), view - start);
        cx.simulate_keystrokes("escape");
        assert_eq!(editing(cx), Some(1));
        busy.set(false);
        cx.simulate_keystrokes("escape");
        assert_eq!((editing(cx), kept.get()), (None, 0));
        // Another selection ends it, and so does a press on another row.
        cx.simulate_keystrokes("f2");
        tree.update(cx, |tree, cx| tree.select(Some(3), cx));
        assert_eq!((editing(cx), kept.get()), (None, 1));
        cx.simulate_click(row_at(&tree, 1, cx), Default::default());
        cx.simulate_keystrokes("f2");
        assert_eq!(editing(cx), Some(1));
        cx.simulate_click(row_at(&tree, 3, cx), Default::default());
        assert_eq!((editing(cx), kept.get()), (None, 2));
    }

    #[gpui::test]
    fn a_nodes_text_is_edited_in_place(cx: &mut gpui::TestAppContext) {
        let (tree, mut cx) = rows(true, cx);
        let cx = &mut cx;
        let edited = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let events = edited.clone();
        cx.update(|_, cx| {
            cx.subscribe(&tree, move |_, event, _| {
                if let TreeEvent::Edited { id, text } = event {
                    events.borrow_mut().push((*id, text.clone()));
                }
            })
            .detach()
        });
        let editing = |cx: &gpui::VisualTestContext| tree.read_with(cx, |tree, _| tree.editing().copied());
        let tree_has_focus = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| tree.read(cx).focus_handle.is_focused(window) && !tree.read(cx).is_editor_focused(window, cx))
        };
        // Not without a text to edit.
        cx.simulate_click(row_at(&tree, 1, cx), Default::default());
        cx.simulate_keystrokes("f2");
        assert_eq!(editing(cx), None);
        tree.update(cx, |tree, _| tree.set_editable(|&id, _| (id != 2).then(|| format!("row {id}"))));
        cx.simulate_keystrokes("f2");
        assert_eq!((editing(cx), tree_has_focus(cx)), (Some(1), false));
        // The tree's keys and its speed search are the field's.
        cx.simulate_keystrokes("down");
        cx.simulate_input("new name");
        assert_eq!(editing(cx), Some(1));
        cx.simulate_keystrokes("enter");
        assert_eq!((editing(cx), tree_has_focus(cx)), (None, true));
        assert_eq!(edited.take(), [(1, String::from("new name"))]);
        // Escape, a press on another row and another selection change nothing.
        cx.simulate_keystrokes("f2 x escape");
        assert_eq!((editing(cx), tree_has_focus(cx)), (None, true));
        cx.simulate_keystrokes("f2 x");
        cx.simulate_click(row_at(&tree, 3, cx), Default::default());
        assert_eq!((editing(cx), tree_has_focus(cx)), (None, true));
        cx.simulate_keystrokes("f2 x");
        assert_eq!(editing(cx), Some(3));
        tree.update(cx, |tree, cx| tree.select(Some(2), cx));
        cx.run_until_parked();
        assert_eq!((editing(cx), tree_has_focus(cx)), (None, true));
        // The one that can't be edited.
        cx.simulate_keystrokes("f2");
        assert_eq!(editing(cx), None);
        assert!(edited.take().is_empty());
    }

    /// Where the reference's tree with a hidden root went from each row, and with Shift from one to the next.
    #[gpui::test]
    fn actions_go_to_parents_and_siblings(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            bind_keys(cx);
        });
        for several in [false, true] {
            let (tree, mut cx) = cx.add_window_view(|window, cx| {
                let (leaf, branch) = (TreeNode::leaf, TreeNode::branch);
                let ui = branch("ui", vec![leaf("a.rs"), leaf("b.rs")]);
                let source = branch("src", vec![ui, branch("empty", vec![]), branch("util", vec![leaf("c.rs")]), leaf("lib.rs")]);
                let docs = branch("docs", vec![leaf("one"), leaf("two")]);
                let mut tree = Tree::new(TreeLayout::from_theme(cx), |_, _, _, _| paint_nothing(), cx);
                tree.set_roots(vec![source, leaf("README"), docs, leaf("LICENSE")], cx);
                for id in ["src", "ui", "util", "docs"] {
                    tree.set_expanded(id, true, cx);
                }
                tree.set_multiple_selection(several);
                window.focus(&tree.focus_handle(cx), cx);
                tree
            });
            let cx = &mut cx;
            cx.run_until_parked_with_frame();
            for (id, expected) in [
                ("Tree-selectNextSibling", [8, 4, 3, 3, 5, 7, 6, 7, 9, 12, 11, 11, 12]),
                ("Tree-selectPreviousSibling", [0, 1, 2, 2, 1, 4, 6, 5, 0, 8, 10, 10, 9]),
                ("Tree-selectParentNoCollapse", [0, 0, 1, 1, 0, 0, 5, 0, 5, 5, 9, 9, 9]),
            ] {
                let went = (0..13).map(|row| {
                    tree.update(cx, |tree, cx| tree.select_index(row, cx));
                    cx.dispatch_action(crate::PerformAction { id: id.into() });
                    tree.read_with(cx, |tree, _| tree.selected_index().expect("a selected row"))
                });
                assert_eq!(went.collect::<Vec<_>>(), expected, "{id}");
            }
            let state = |tree: &Tree<&'static str>| {
                let rows = tree.rows().iter().enumerate().filter(|(_, row)| tree.is_selected(&row.id));
                let rows = rows.map(|(index, _)| index.to_string()).collect::<Vec<_>>();
                format!("{}:{}", rows.join(","), tree.lead_index().expect("a lead"))
            };
            tree.update(cx, |tree, cx| tree.select_index(3, cx));
            let states = "shift-down shift-up shift-up shift-up shift-down down shift-up up".split(' ').map(|key| {
                cx.simulate_keystrokes(key);
                tree.read_with(cx, |tree, _| state(tree))
            });
            let expected = if several { "3,4:4 3:3 2,3:2 1,2,3:1 2,3:2 3:3 2,3:2 1:1" } else { "3:4 3:3 2:2 1:1 2:2 3:3 2:2 1:1" };
            assert_eq!(states.collect::<Vec<_>>().join(" "), expected);
        }
    }

    /// What the reference's trees did with clicks, with the menu shortcut key and Shift, and with the arrows after them.
    #[gpui::test]
    fn clicks_select_as_in_the_reference(cx: &mut gpui::TestAppContext) {
        let none = gpui::Modifiers::none();
        let toggle = cx.update(|cx| gpui::Modifiers::secondary_key(cx));
        let shift = gpui::Modifiers::shift();
        let both = gpui::Modifiers { shift: true, ..toggle };
        type Steps<'a> = &'a [(Result<(usize, gpui::Modifiers), &'a str>, &'a [usize], usize)];
        let several: Steps = &[
            (Ok((1, none)), &[1], 1),
            (Ok((4, toggle)), &[1, 4], 4),
            (Ok((1, toggle)), &[4], 1),
            (Err("down"), &[2], 2),
            (Ok((5, none)), &[5], 5),
            (Ok((5, toggle)), &[], 5),
            (Err("up"), &[4], 4),
            (Ok((2, none)), &[2], 2),
            (Ok((5, shift)), &[2, 3, 4, 5], 2),
            (Ok((3, toggle)), &[2, 4, 5], 3),
            (Ok((0, both)), &[0, 4, 5], 3),
            (Ok((6, shift)), &[3, 4, 5, 6], 3),
            (Ok((1, none)), &[1], 1),
            (Ok((4, toggle)), &[1, 4], 4),
            (Ok((6, both)), &[1, 4, 5, 6], 4),
            (Ok((2, both)), &[1, 2, 3, 4, 5, 6], 4),
            (Ok((5, toggle)), &[1, 2, 3, 4, 6], 5),
            (Ok((3, both)), &[1, 2, 3, 6], 5),
        ];
        let single: Steps = &[
            (Ok((1, none)), &[1], 1),
            (Ok((1, toggle)), &[], 1),
            (Err("down"), &[2], 2),
            (Ok((1, toggle)), &[1], 1),
            (Ok((3, toggle)), &[3], 3),
            (Ok((5, shift)), &[5], 5),
            (Ok((5, both)), &[5], 5),
            (Ok((5, toggle)), &[], 5),
            (Ok((2, both)), &[2], 2),
        ];
        for (is_single, steps) in [(false, several), (true, single)] {
            let (tree, mut cx) = rows(!is_single, cx);
            let cx = &mut cx;
            for (step, selected, anchor) in steps {
                match step {
                    Ok((row, modifiers)) => cx.simulate_click(row_at(&tree, *row, cx), *modifiers),
                    Err(key) => cx.simulate_keystrokes(key),
                }
                let state = tree.read_with(cx, |tree, _| (tree.selection().into_iter().copied().collect::<Vec<_>>(), tree.anchor));
                assert_eq!(state, (selected.to_vec(), Some(*anchor)), "single {is_single}, after {step:?}");
            }
            cx.simulate_mouse_down(row_at(&tree, 4, cx), MouseButton::Middle, none);
            assert!(tree.read_with(cx, |tree, _| tree.selection() == [&4]));
        }
    }

    /// `DefaultTreeSelectionModel`: single rows follow each other as they were clicked, a range goes from the top down.
    #[gpui::test]
    fn the_selection_keeps_its_order(cx: &mut gpui::TestAppContext) {
        let (tree, mut cx) = rows(true, cx);
        let cx = &mut cx;
        let toggle = cx.update(|_, cx| gpui::Modifiers::secondary_key(cx));
        let (none, shift) = (gpui::Modifiers::none(), gpui::Modifiers::shift());
        let steps: &[(usize, gpui::Modifiers, &[usize], usize)] = &[
            (5, none, &[5], 5),
            (2, toggle, &[5, 2], 2),
            (7, toggle, &[5, 2, 7], 7),
            (2, toggle, &[5, 7], 7),
            (6, none, &[6], 6),
            (4, shift, &[4, 5, 6], 4),
            (8, toggle, &[4, 5, 6, 8], 8),
            (8, toggle, &[4, 5, 6], 6),
        ];
        for (row, modifiers, order, lead) in steps {
            cx.simulate_click(row_at(&tree, *row, cx), *modifiers);
            let state = tree.read_with(cx, |tree, _| (tree.selection_order(), tree.selected().copied()));
            assert_eq!(state, (order.to_vec(), Some(*lead)), "after {row}");
        }
        // What has gone leaves the others as they are, and Select All goes from the top down.
        tree.update(cx, |tree, cx| tree.select_many(vec![7, 1, 3], cx));
        tree.update(cx, |tree, cx| tree.set_roots((0..7).map(TreeNode::leaf).collect(), cx));
        assert_eq!(tree.read_with(cx, |tree, _| (tree.selection_order(), tree.selected().copied())), (vec![1, 3], Some(3)));
        cx.update(|window, cx| tree.update(cx, |tree, cx| tree.select_all(&SelectAll, window, cx)));
        assert_eq!(tree.read_with(cx, |tree, _| (tree.selection_order(), tree.selected().copied())), ((0..7).collect(), Some(3)));
    }

    #[gpui::test]
    fn a_double_click_opens_on_release(cx: &mut gpui::TestAppContext) {
        let (tree, mut cx) = rows(false, cx);
        let cx = &mut cx;
        let opened = Rc::new(std::cell::Cell::new(0));
        let count = opened.clone();
        let _events = cx.update(|_, cx| {
            cx.subscribe(&tree, move |_, event: &TreeEvent<usize>, _| {
                if matches!(event, TreeEvent::Activated(2)) {
                    count.set(count.get() + 1);
                }
            })
        });
        let at = row_at(&tree, 2, cx);
        cx.simulate_click(at, gpui::Modifiers::none());
        let press = |cx: &mut gpui::VisualTestContext| {
            cx.simulate_event(MouseDownEvent { position: at, click_count: 2, button: MouseButton::Left, ..Default::default() });
        };
        let release = |by: f32, cx: &mut gpui::VisualTestContext| {
            let position = gpui::point(at.x + px(by), at.y);
            cx.simulate_event(gpui::MouseUpEvent { position, click_count: 2, button: MouseButton::Left, ..Default::default() });
        };
        press(cx);
        assert_eq!(opened.get(), 0);
        release(3., cx);
        assert_eq!(opened.get(), 1);
        press(cx);
        release(4., cx);
        assert_eq!(opened.get(), 1, "the mouse went away between the press and the release");
    }

    #[gpui::test]
    fn the_selected_rows_are_copied(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            bind_keys(cx);
        });
        let (tree, mut cx) = cx.add_window_view(|window, cx| {
            let mut tree = Tree::new(TreeLayout::from_theme(cx), |_, _, _, _| paint_nothing(), cx);
            tree.set_roots(["docs", "src", "target"].map(TreeNode::leaf).to_vec(), cx);
            tree.set_multiple_selection(true);
            tree.set_search_text(|id| format!("the {id}"));
            tree.select(Some("docs"), cx);
            window.focus(&tree.focus_handle(cx), cx);
            tree
        });
        let cx = &mut cx;
        let copy = if cfg!(target_os = "macos") { "cmd-c" } else { "ctrl-c" };
        cx.simulate_keystrokes("shift-down");
        cx.simulate_keystrokes(copy);
        assert_eq!(cx.read(crate::clipboard::read).as_deref(), Some("the docs\nthe src"));
        cx.simulate_keystrokes("shift-up");
        assert_eq!(tree.read_with(cx, |tree, _| tree.selected().copied()), Some("docs"));
        // The keymap's action comes first, and goes on to the tree's key if nothing handles it.
        cx.update(|_, cx| {
            crate::clipboard::write(String::new(), cx);
            cx.bind_keys([KeyBinding::new(copy, crate::PerformAction { id: "$Copy".into() }, None)]);
        });
        cx.simulate_keystrokes(copy);
        assert_eq!(cx.read(crate::clipboard::read).as_deref(), Some("the docs"));
    }

    #[gpui::test]
    fn a_tree_can_copy_paths(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            bind_keys(cx);
        });
        let (_, mut cx) = cx.add_window_view(|window, cx| {
            let mut tree = Tree::new(TreeLayout::from_theme(cx), |_, _, _, _| paint_nothing(), cx);
            let editor = TreeNode::branch("editor", vec![TreeNode::leaf("caret"), TreeNode::leaf("folding")]);
            tree.set_roots(vec![TreeNode::branch("src", vec![editor, TreeNode::leaf("main")]), TreeNode::leaf("docs")], cx);
            tree.expand_all_of(["src", "editor"], cx);
            tree.set_multiple_selection(true);
            // What is searched is another text, and one without a text to copy is left out.
            tree.set_search_text(|id| format!("the {id}"));
            tree.set_copied_text(|path, _| if path.ends_with(&["caret"]) { String::new() } else { path.join(" | ") });
            window.focus(&tree.focus_handle(cx), cx);
            tree
        });
        let cx = &mut cx;
        cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-a cmd-c" } else { "ctrl-a ctrl-c" });
        let copied = "src\nsrc | editor\nsrc | editor | folding\nsrc | main\ndocs";
        assert_eq!(cx.read(crate::clipboard::read).as_deref(), Some(copied));
    }

    #[gpui::test]
    fn the_menu_can_be_asked_for_with_the_keyboard(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            bind_keys(cx);
            cx.bind_keys([KeyBinding::new("menu", crate::PerformAction { id: crate::SHOW_CONTEXT_MENU.into() }, None)]);
        });
        let (tree, mut cx) = cx.add_window_view(|window, cx| {
            let mut tree =
                Tree::new(TreeLayout { row_height: 24., inset_top: 0., ..TreeLayout::from_theme(cx) }, |_, _, _, _| paint_nothing(), cx);
            tree.set_roots((0..40).map(TreeNode::leaf).collect(), cx);
            tree.set_multiple_selection(true);
            window.focus(&tree.focus_handle(cx), cx);
            tree
        });
        let cx = &mut cx;
        cx.simulate_resize(gpui::size(px(300.), px(240.)));
        let asked = Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = asked.clone();
        cx.update(|_, cx| {
            cx.subscribe(&tree, move |_, event: &TreeEvent<i32>, _| {
                if let TreeEvent::ContextMenu { id, position } = event {
                    seen.borrow_mut().push((*id, *position));
                }
            })
            .detach();
        });
        let ask = |selected: &[i32], cx: &mut gpui::VisualTestContext| {
            tree.update(cx, |tree, _| tree.set_selection_order(selected.to_vec(), selected.last().copied()));
            cx.simulate_keystrokes("menu");
            cx.run_until_parked_with_frame();
            asked.borrow_mut().pop().expect("the menu")
        };
        // Nothing selected: what is in the middle.
        assert_eq!(ask(&[], cx), (Some(5), point(px(150.), px(120.))));
        // The one closest to the middle, at its bottom.
        let (row, place) = ask(&[0, 6, 9], cx);
        assert_eq!((row, place.y), (Some(6), px(7. * 24. - 1.)));
        // It comes into view, with two rows under it.
        let (row, place) = ask(&[20], cx);
        assert_eq!((row, place.y), (Some(20), px(240. - 2. * 24. - 1.)));
        assert_eq!(tree.read_with(cx, |tree, _| tree.popup_location()), Some(place));
    }

    fn layout(inset_left: f32) -> TreeLayout {
        TreeLayout {
            inset_left,
            inset_right: inset_left,
            inset_top: 0.,
            inset_bottom: 0.,
            left_indent: 7,
            right_indent: 11,
            row_height: 24.,
            additional_rows: ADDITIONAL_ROWS,
            default_row_height: 24.,
        }
    }

    #[test]
    fn additional_row_fits_the_viewport() {
        // One `Tree.rowHeight` row below the last, as the Settings tree's 22 rows of 25 make it
        // 574 tall in a 573 viewport; never more than the viewport less a row.
        let settings = TreeLayout { row_height: 25., ..layout(0.) };
        assert_eq!(22. * settings.row_height + settings.additional_height(573.), 574.);
        assert_eq!(settings.additional_height(30.), 6.);
        assert_eq!(settings.additional_height(10.), 0.);
    }

    #[test]
    fn offsets_follow_classic_painter() {
        // The changes tree (insets 12): its first level's renderer at 31, 19 more per level, the
        // control a level's indent before the renderer.
        let changes = layout(12.);
        assert_eq!(changes.renderer_x(1), 31.);
        assert_eq!(changes.renderer_x(2), 50.);
        assert_eq!(changes.control_x(1), 12.);
        assert_eq!(changes.renderer_x(3) - changes.control_x(3), 19.);
    }

    #[test]
    fn moved_nodes_are_those_out_of_order() {
        let nodes = |ids: &[u32]| ids.iter().map(|id| TreeNode::branch(*id, vec![TreeNode::leaf(id * 10)])).collect::<Vec<_>>();
        let moved = |old: &[u32], new: &[u32]| {
            let mut moved = HashSet::new();
            moved_nodes(&nodes(old), &nodes(new), &mut moved);
            let mut moved: Vec<_> = moved.into_iter().collect();
            moved.sort_unstable();
            moved
        };
        assert!(moved(&[1, 2, 3], &[1, 4, 3]).is_empty());
        // Of two that change places the first stays.
        assert_eq!(moved(&[1, 2], &[2, 1]), [2, 20]);
        // One that goes from the front to the back moves, rather than those it passes.
        assert_eq!(moved(&[1, 2, 3, 4], &[2, 3, 4, 1]), [1, 10]);
        assert_eq!(moved(&[1, 2, 3, 4], &[4, 1, 2, 3]), [4, 40]);
    }
}
