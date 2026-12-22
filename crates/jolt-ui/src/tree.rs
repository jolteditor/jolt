// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/ui.tree/src/com/intellij/ui/tree/ui/DefaultTreeUI.java (row and selection painting)
// - platform/ui.tree/src/com/intellij/ui/tree/ui/Control.java
// - platform/ui.tree/src/com/intellij/ui/tree/ui/ClassicPainter.java (control and renderer offsets)
// - platform/platform-api/src/com/intellij/ui/treeStructure/Tree.java (selection on right click)
// - platform/platform-api/src/com/intellij/ui/AutoScrollToSourceHandler.kt
// - platform/platform-impl/src/com/intellij/ui/TreeSpeedSearch.java
// - platform/platform-impl/src/com/intellij/ui/SpeedSearchBase.java
// - platform/util/ui/src/com/intellij/ui/SmartExpander.java
// - platform/platform-api/src/com/intellij/util/ui/tree/TreeUtil.java
// - platform/platform-api/src/com/intellij/ide/DefaultTreeExpander.kt

//! A tree (`JTree` as IntelliJ's `Tree` sets it up): rows of nodes with their depth, an expand
//! control before the expandable ones, a selection, the keyboard, a scroll bar over it, and a
//! renderer the owner supplies for each row's cell.
//!
//! The owner keeps its own model and gives the tree its structure as [`TreeNode`]s of ids
//! ([`Tree::set_roots`]), rebuilding it when its model changes or when the tree expands a node
//! whose children it loads lazily. The tree keeps the expansion, the selection and the scroll
//! position, and reports what the user does as [`TreeEvent`]s.

use std::collections::HashSet;
use std::hash::Hash;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle,
    Focusable, InteractiveElement, IntoElement, KeyBinding, MouseButton, MouseDownEvent, ParentElement, Pixels, Point, Render,
    SharedString, StatefulInteractiveElement as _, Styled, UTF16Selection, Window, actions, canvas, div, px,
};
use std::ops::Range;

use crate::current_theme::tree;
use crate::icons::general;
use crate::scrollbar::{self, Axis, ScrollRange, Scrollbar};
use crate::uniform_list::{ScrollStrategy, UniformListScrollHandle, uniform_list};
use crate::{ActiveTheme, icon};

actions!(
    tree,
    [
        SelectPrevious,
        SelectNext,
        SelectFirst,
        SelectLast,
        SelectAll,
        ExpandSelected,
        CollapseSelected,
        ActivateSelected,
        SpeedSearchEscape,
        SpeedSearchBackspace,
        SpeedSearchDeleteWord
    ]
);

const KEY_CONTEXT: &str = "Tree";

/// The keys of every tree (Swing's `BasicTreeUI` input map: `selectPrevious`, `selectNext`,
/// `selectFirst`, `selectLast`, `selectChild`, `selectParent`; Enter as IntelliJ's trees use it).
pub fn bind_keys(cx: &mut App) {
    crate::speed_search::init(cx);
    cx.bind_keys([
        KeyBinding::new("up", SelectPrevious, Some(KEY_CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(KEY_CONTEXT)),
        KeyBinding::new("home", SelectFirst, Some(KEY_CONTEXT)),
        KeyBinding::new("end", SelectLast, Some(KEY_CONTEXT)),
        KeyBinding::new("right", ExpandSelected, Some(KEY_CONTEXT)),
        KeyBinding::new("left", CollapseSelected, Some(KEY_CONTEXT)),
        KeyBinding::new("enter", ActivateSelected, Some(KEY_CONTEXT)),
        // `Tree.ancestorInputMap`'s selectAll: Cmd+A in the Aqua look and feel, Ctrl+A elsewhere.
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-a", SelectAll, Some(KEY_CONTEXT)),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-a", SelectAll, Some(KEY_CONTEXT)),
        // The speed search's keys, ahead of the keymap's: Escape and the delete-last-word action
        // (registered on the tree) while the popup shows, and a plain Backspace always, which
        // `IdeKeyEventDispatcher` keeps from the keymap for a component with a speed search.
        KeyBinding::new("escape", SpeedSearchEscape, Some(KEY_CONTEXT)),
        KeyBinding::new("backspace", SpeedSearchBackspace, Some(KEY_CONTEXT)),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-backspace", SpeedSearchDeleteWord, Some(KEY_CONTEXT)),
        #[cfg(not(target_os = "macos"))]
        KeyBinding::new("ctrl-backspace", SpeedSearchDeleteWord, Some(KEY_CONTEXT)),
    ]);
}

/// `Popup.separatorInsets`' sides: a separator row's line keeps 8 from the tree's sides.
const SEPARATOR_INSET: f32 = 8.;

/// `DefaultTreeUI.HORIZONTAL_SELECTION_OFFSET`.
pub const HORIZONTAL_SELECTION_OFFSET: f32 = 12.;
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
    /// `TreeUtil.getNodeDepth` under a hidden root: the top nodes are 1.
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

    /// The theme's tree with other insets (a component's own border), the same at both sides.
    pub fn with_insets(cx: &App, left: f32, top: f32, bottom: f32) -> Self {
        Self { inset_left: left, inset_right: left, inset_top: top, inset_bottom: bottom, ..Self::from_theme(cx) }
    }

    fn indents(&self) -> (i32, i32) {
        ((CONTROL_WIDTH / 2).max(self.left_indent), self.right_indent.max(0))
    }

    /// `getControlOffset`: the expand control's x for a node that is not a leaf.
    pub fn control_x(&self, depth: usize) -> f32 {
        let (left, right) = self.indents();
        let levels = (depth as i32 - 1) * (left + right);
        self.inset_left + (levels + left - CONTROL_WIDTH / 2) as f32
    }

    /// `getRendererOffset`: the renderer's x.
    pub fn renderer_x(&self, depth: usize) -> f32 {
        let (left, right) = self.indents();
        let levels = (depth as i32 - 1) * (left + right);
        let offset = (CONTROL_WIDTH + left - CONTROL_WIDTH / 2 + CLASSIC_PAINTER_GAP).max(left + right);
        self.inset_left + (levels + offset) as f32
    }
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
}

/// A row's cell: the renderer reads what the cell shows and returns the painter that draws it, the
/// element filling the renderer's bounds, from its offset to the row's right end (the whole row in
/// the wide style). The painter must draw from what the renderer read, never reading an entity:
/// the expanded item hint paints it in a window of its own, and GPUI runs an entity's window
/// updates in the window that last drew it.
pub type Renderer<T> = dyn Fn(&TreeRow<T>, CellState, &mut Window, &mut App) -> CellPainter;

/// Draws a row's cell, as the renderer returns it.
pub type CellPainter = crate::expandable_items::ItemPainter;

/// A painter drawing `element` (an element of data, such as a `ColoredCell`), each time a copy.
pub fn paint_element<E: IntoElement + Clone + 'static>(element: E) -> CellPainter {
    Rc::new(move |_, _| element.clone().into_any_element())
}

/// A painter drawing `element` once, for a tree that shows no hint (the wide style): the row's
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
}

/// Whether a row is a separator, and the icon a row draws where its expand control would be.
type RowCheck<T> = dyn Fn(&T) -> bool;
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
    rows: Vec<TreeRow<T>>,
    expanded: HashSet<T>,
    selected: Option<T>,
    /// With `DISCONTIGUOUS_TREE_SELECTION`, the other selected rows beside the lead, and the row
    /// a Shift click extends from.
    multiple: bool,
    also_selected: Vec<T>,
    anchor: Option<T>,
    hovered: Option<T>,
    layout: TreeLayout,
    style: TreeStyle,
    /// `TreeHoverListener`: the hovered row is painted like a selection.
    hover_painting: bool,
    /// `RenderingUtil.ALWAYS_PAINT_SELECTION_AS_FOCUSED`: focused while the window is active.
    always_focused: bool,
    /// `SmartExpander`: the only child of an expanded node expands too, and a collapsed node's
    /// expanded children collapse.
    search_text: Option<Rc<dyn Fn(&T, &App) -> String>>,
    /// The speed search's popup while it shows (`TreeSpeedSearch`), and the matcher for the
    /// pattern last matched (`SpeedSearchComparator.getRecentSearchText`), which renderers mark.
    speed_search: Option<crate::speed_search::SearchPopup>,
    search_matcher: Option<(String, Rc<crate::name_matcher::MinusculeMatcher>)>,
    /// The viewport's height at the last paint, to tell whether a row shows.
    view_height: f32,
    /// The row to bring to the middle once the view's height is known (`showRowCentered`).
    center_row: Option<usize>,
    /// Where the speed search's popup was placed in the window, for an input method's candidate
    /// window.
    search_popup_origin: Point<Pixels>,
    actionable: Option<Rc<RowCheck<T>>>,
    single_click_dirs: bool,
    /// `ChangesTree`: a double click on any row activates it, a folder's too, and toggles none
    /// (`getToggleClickCount` -1, `ChangesTreeHandlers`).
    double_click_any_row: bool,
    smart_expander: bool,
    /// A row's own background, under the selection (`Tree.getFileColorFor`).
    row_background: Option<Rc<RowBackground<T>>>,
    empty_text: Option<SharedString>,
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
    cache_width: bool,
    /// The renderers end at the view's right edge however wide they would be, and the tree doesn't
    /// scroll sideways (`RenderingHelper` with `HORIZONTAL_SCROLLBAR_NEVER`); an expanded one is
    /// drawn in full.
    shrinks: bool,
    /// Rows that Enter reports rather than toggles (an action registered on the tree with Enter).
    enter_rows: Option<Rc<RowCheck<T>>>,
    measured: Option<MeasuredTree>,
    /// The rows' width at the last render, the widest row's.
    content_width: Option<f32>,
    /// A popup's tree (`GitBranchesPopupBase`'s): the selection follows the mouse, one click
    /// expands or opens (`toggleClickCount` 1), and the keys cycle round.
    pub drag_rows: bool,
    popup: bool,
    /// Rows drawn as separators, which can't be selected (`createTreeSeparator`).
    separators: Option<Rc<RowCheck<T>>>,
    /// Icons drawn in rows' control slots (`Control.CUSTOM_CONTROL`).
    custom_controls: Option<Rc<ControlIcon<T>>>,
    /// `RenderingUtil.CUSTOM_SELECTION_BACKGROUND` set to the focused selection: painted so
    /// whatever has the focus.
    selection_always_focused: bool,
    /// The hint showing the rest of a row cut off at the view's edge (`TreeExpandableItemsHandler`),
    /// keyed by the row, and the view's right edge.
    expandable: crate::expandable_items::ExpandableItemsHandler<T>,
    view_right: Option<Pixels>,
    /// What the hint's listeners last saw: the selection's lead and size, the rows (counted by
    /// `rows_generation`) and whether the tree had the focus.
    expandable_seen: (Option<T>, usize, u64),
    rows_generation: u64,
}

struct MeasuredTree {
    family: SharedString,
    size: Pixels,
    widest: (usize, f32),
}

type RowBackground<T> = dyn Fn(&T, &App) -> Option<gpui::Hsla>;
type CellWidth<T> = dyn Fn(&TreeRow<T>, &Window, &App) -> f32;

pub struct TreeDrop<T>(pub T, pub T);
struct DragRow<T>(T);
struct RowImage;
impl Render for RowImage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}
impl<T: TreeId> EventEmitter<TreeDrop<T>> for Tree<T> {}

impl<T: TreeId> EventEmitter<TreeEvent<T>> for Tree<T> {}

/// AutoScrollToSourceHandler distinguishes an explicit click from keyboard
/// navigation. Programmatic selections and context clicks do neither.
pub struct AutoScrollToSource<T> {
    pub id: T,
    pub clicked: bool,
}
impl<T: TreeId> EventEmitter<AutoScrollToSource<T>> for Tree<T> {}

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
        Self {
            appearance: TreeAppearance::default(),
            roots: Vec::new(),
            rows: Vec::new(),
            expanded: HashSet::new(),
            selected: None,
            multiple: false,
            also_selected: Vec::new(),
            anchor: None,
            hovered: None,
            layout,
            style: TreeStyle::Default,
            hover_painting: false,
            always_focused: false,
            search_text: None,
            speed_search: None,
            search_matcher: None,
            view_height: 0.,
            center_row: None,
            search_popup_origin: Point::default(),
            actionable: None,
            single_click_dirs: false,
            double_click_any_row: false,
            smart_expander: false,
            row_background: None,
            empty_text: None,
            origin: Point::default(),
            renderer: Rc::new(renderer),
            focus_handle: cx.focus_handle().tab_stop(true),
            scroll_handle,
            scrollbar,
            horizontal_scrollbar,
            cell_width: None,
            expandable: Default::default(),
            view_right: None,
            expandable_seen: (None, 0, 0),
            rows_generation: 0,
            cache_width: false,
            shrinks: false,
            enter_rows: None,
            measured: None,
            content_width: None,
            drag_rows: false,
            popup: false,
            separators: None,
            custom_controls: None,
            selection_always_focused: false,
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
        self.measured = None;
    }

    /// Shrinks long renderers to the view, for a tree in a scroll pane without a horizontal bar;
    /// `width` gives a row's renderer width, for its hint.
    pub fn set_shrinking_rows(&mut self, width: impl Fn(&TreeRow<T>, &Window, &App) -> f32 + 'static) {
        self.set_cell_width(width);
        self.shrinks = true;
    }

    /// Opt in only for renderers whose widths depend exclusively on the rows,
    /// tree layout and UI font. Other trees may show changing badges or labels.
    pub fn cache_row_width(&mut self) {
        self.cache_width = true;
    }

    /// While the tree scrolls sideways, the visible part of it: where it starts in the rows and how
    /// wide it is (`RenderingHelper`'s view bounds).
    fn view_bounds(&self) -> Option<(f32, f32)> {
        let content = self.content_width?;
        let handle = self.scroll_handle.0.borrow();
        let view_width = f32::from(handle.last_item_size?.item.width);
        (content > view_width).then(|| (-f32::from(handle.base_handle.offset().x), view_width))
    }

    /// The widest row and the rows' width: the renderer's start, its preferred width and the
    /// right inset, as `BasicTreeUI.getPreferredSize` sums the rows' bounds.
    fn widest_row(&mut self, window: &Window, cx: &App) -> Option<(usize, f32)> {
        if self.shrinks {
            return None;
        }
        let width = self.cell_width.as_ref()?;
        let theme = cx.theme();
        if let Some(measured) = &self.measured
            && measured.family == theme.ui_font_family
            && measured.size == theme.ui_font_size
        {
            return Some(measured.widest);
        }
        let widest = self
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| {
                // `BasicTreeUI.getPreferredSize`: the rows' right edges (their renderer's x counts
                // the left inset) and the right inset.
                let start = match self.style {
                    TreeStyle::Default => self.layout().renderer_x(row.depth),
                    TreeStyle::Wide => self.layout.inset_left,
                };
                (index, start + width(row, window, cx) + self.layout.inset_right)
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))?;
        if self.cache_width {
            self.measured = Some(MeasuredTree { family: theme.ui_font_family.clone(), size: theme.ui_font_size, widest });
        }
        Some(widest)
    }

    /// `Tree.setFileColorsEnabled`: colors for whole rows, under the selection.
    pub fn set_row_background(&mut self, background: impl Fn(&T, &App) -> Option<gpui::Hsla> + 'static) {
        self.row_background = Some(Rc::new(background));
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
        self.measured = None;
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
        Some(self.origin.y + px(self.layout.inset_top + index as f32 * self.layout.row_height + scroll))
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

    /// The same for texts that are read from the app's state.
    pub fn set_dynamic_search_text(&mut self, text: impl Fn(&T, &App) -> String + 'static) {
        self.search_text = Some(Rc::new(text));
    }

    /// Whether the speed search's popup shows (`isPopupActive`).
    pub fn speed_search_active(&self) -> bool {
        self.speed_search.is_some()
    }

    /// `SpeedSearchComparator.obtainMatcher`: the matcher for `pattern`, kept for the renderers.
    fn search_matcher(&mut self, pattern: &str) -> Rc<crate::name_matcher::MinusculeMatcher> {
        if let Some((recent, matcher)) = &self.search_matcher
            && recent == pattern
        {
            return matcher.clone();
        }
        let matcher = Rc::new(crate::speed_search::Comparator::TREE.matcher(pattern));
        self.search_matcher = Some((pattern.to_owned(), matcher.clone()));
        matcher
    }

    /// `isMatchingElement`: the row's text (`getElementText`) matches the pattern.
    fn row_matches(&mut self, index: usize, pattern: &str, cx: &App) -> bool {
        let Some(text) = self.search_text.clone() else { return false };
        let matcher = self.search_matcher(pattern);
        matcher.matching_fragments(&text(&self.rows[index].id, cx)).is_some()
    }

    /// `TreeSpeedSearch.getSelectedIndex`: the first selected row (`getSelectionRows()[0]`).
    fn first_selected_index(&self) -> Option<usize> {
        self.rows.iter().position(|row| self.is_selected(&row.id))
    }

    /// `findElement`: the first match from the selected row down, then from the top to it.
    fn find_element(&mut self, pattern: &str, cx: &App) -> Option<usize> {
        let pattern = pattern.trim().to_owned();
        let start = self.first_selected_index().unwrap_or(0);
        (start..self.rows.len()).chain(0..start).find(|&index| self.row_matches(index, &pattern, cx))
    }

    /// `findNextElement` and `findPreviousElement`: the next match past the selected row, round
    /// from the other end (`UISettings.cycleScrolling`, on by default), else the selected row if
    /// it matches.
    fn find_next_element(&mut self, pattern: &str, down: bool, cx: &App) -> Option<usize> {
        let pattern = pattern.trim().to_owned();
        let len = self.rows.len();
        let selected = self.first_selected_index();
        if down {
            let from = selected.map_or(0, |index| index + 1);
            let found = (from..len).chain(0..len).find(|&index| self.row_matches(index, &pattern, cx));
            return found.or_else(|| selected.filter(|&index| self.row_matches(index, &pattern, cx)));
        }
        let selected = selected?;
        let found = (0..selected).rev().chain((0..len).rev()).find(|&index| self.row_matches(index, &pattern, cx));
        found.or_else(|| Some(selected).filter(|&index| self.row_matches(index, &pattern, cx)))
    }

    /// `findFirstElement` and `findLastElement`.
    fn find_edge_element(&mut self, pattern: &str, first: bool, cx: &App) -> Option<usize> {
        let pattern = pattern.trim().to_owned();
        let len = self.rows.len();
        if first {
            (0..len).find(|&index| self.row_matches(index, &pattern, cx))
        } else {
            (0..len).rev().find(|&index| self.row_matches(index, &pattern, cx))
        }
    }

    /// `TreeSpeedSearch.selectElement` (`TreeUtil.selectPath`): the row alone selected, centered
    /// in the view unless it already shows.
    fn select_found(&mut self, index: usize, cx: &mut Context<Self>) {
        let id = self.rows[index].id.clone();
        let shows = self.row_shows(index);
        self.set_selected(Some(id), false, cx);
        if !shows {
            self.scroll_handle.scroll_to_item(index, ScrollStrategy::Center);
        }
    }

    /// Whether any part of the row shows in the view.
    fn row_shows(&self, index: usize) -> bool {
        let layout = self.layout();
        let offset = -f32::from(self.scroll_handle.0.borrow().base_handle.offset().y);
        let top = layout.inset_top + index as f32 * layout.row_height;
        offset < top + layout.row_height && top < offset + self.view_height
    }

    /// `SearchPopup.updateSelection`: a match is selected and the text shows normally; without
    /// one the text turns red and the selection stays.
    fn update_search_selection(&mut self, found: Option<usize>, cx: &mut Context<Self>) {
        if let Some(index) = found {
            self.select_found(index, cx);
        }
        if let Some(popup) = &mut self.speed_search {
            popup.set_error(found.is_none());
        }
        cx.notify();
    }

    /// `SpeedSearchBase.showPopup`: the popup with `text`, the first match from the selection
    /// selected. It closes when the tree loses the focus (`focusLost`).
    pub fn start_search(&mut self, initial: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.search_text.is_none() {
            return;
        }
        let first = self.speed_search.is_none();
        self.speed_search = Some(crate::speed_search::SearchPopup::new(initial));
        let found = self.find_element(initial, cx);
        self.update_search_selection(found, cx);
        if first {
            cx.on_blur(&self.focus_handle, window, |this, _, cx| this.hide_search(cx)).detach();
        }
        self.start_search_blink(cx);
    }

    /// `hidePopup`: the popup goes, and with it the renderers' highlights.
    pub fn hide_search(&mut self, cx: &mut Context<Self>) {
        if self.speed_search.take().is_some() {
            self.search_matcher = None;
            cx.notify();
        }
    }

    /// The field's caret blinks (`TextField.caretBlinkRate`), starting over after each change.
    fn start_search_blink(&mut self, cx: &mut Context<Self>) {
        let Some(popup) = &self.speed_search else { return };
        let epoch = popup.blink_epoch;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                let alive = this
                    .update(cx, |this, cx| match &mut this.speed_search {
                        Some(popup) if popup.blink_epoch == epoch => {
                            popup.blink();
                            cx.notify();
                            true
                        }
                        _ => false,
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
        })
        .detach();
    }

    /// The pattern changed: find from the selection again (`processKeyEvent` with no navigation
    /// key: `findElement`).
    fn search_text_changed(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.speed_search.as_ref().map(|popup| popup.text().to_owned()) else { return };
        let found = self.find_element(&text, cx);
        self.update_search_selection(found, cx);
        self.start_search_blink(cx);
    }

    /// `SpeedSearchBase.processKeyEvent`, the tree's key listener: the popup takes the keys while it
    /// shows, and a letter, digit or punctuation mark typed over the tree opens it. Typing doesn't
    /// stop the key from going on, as Swing consumes the typed event, not the press.
    fn search_key(&mut self, e: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.search_text.is_none() {
            return;
        }
        let k = &e.keystroke;
        let key = k.key.as_str();
        let navigation = matches!(key, "up" | "down" | "home" | "end");
        if k.modifiers.alt && !navigation {
            return;
        }
        if k.modifiers.shift && (navigation || matches!(key, "pageup" | "pagedown")) {
            return;
        }
        // Typed text comes through the tree's input handler (`EntityInputHandler`), as Swing's
        // speed search takes typed characters and input methods' text; the page keys close the
        // popup and go on (Up, Down, Home, End, Enter, Left, Right, Escape and Backspace come
        // through the tree's actions).
        let _ = window;
        if self.speed_search.is_some() && matches!(key, "pageup" | "pagedown") {
            self.hide_search(cx);
        }
    }

    /// The keymap's navigation actions while the popup shows (`getNavigationKeyCode`): caret up and
    /// Find Previous go to the previous match, caret down and Find Next to the next, line start and
    /// end to the first and last; the speed search action (and Find) opens the popup.
    fn search_action(&mut self, action: &crate::PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        // The delete-last-word action, registered on the tree, outranks the keymap's action for its
        // shortcut (Delete's Cmd+Backspace) while it's enabled.
        if crate::speed_search::is_delete_word_keystroke()
            && let Some(popup) = &mut self.speed_search
            && !popup.text().is_empty()
        {
            if popup.delete_last_word() {
                self.search_text_changed(cx);
            }
            return;
        }
        if self.search_text.is_some() && matches!(action.id.as_ref(), "SpeedSearch" | "Find") {
            if self.speed_search.is_none() {
                self.start_search("", window, cx);
            }
            return;
        }
        let Some(text) = self.speed_search.as_ref().map(|popup| popup.text().to_owned()) else { return cx.propagate() };
        let found = match action.id.as_ref() {
            "EditorUp" | "FindPrevious" => self.find_next_element(&text, false, cx),
            "EditorDown" | "FindNext" => self.find_next_element(&text, true, cx),
            "EditorLineStart" => self.find_edge_element(&text, true, cx),
            "EditorLineEnd" => self.find_edge_element(&text, false, cx),
            _ => return cx.propagate(),
        };
        self.update_search_selection(found, cx);
    }

    pub fn smart_expander(mut self, on: bool) -> Self {
        self.smart_expander = on;
        self
    }

    pub fn set_layout(&mut self, layout: TreeLayout, cx: &mut Context<Self>) {
        if self.layout != layout {
            self.layout = layout;
            self.measured = None;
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
        if self.empty_text != text {
            self.empty_text = text;
            cx.notify();
        }
    }

    /// Replaces the structure, keeping the expansion and the selection where their nodes remain.
    pub fn set_roots(&mut self, roots: Vec<TreeNode<T>>, cx: &mut Context<Self>) {
        self.roots = roots;
        self.rebuild_rows();
        if let Some(selected) = &self.selected
            && !self.rows.iter().any(|row| &row.id == selected)
            && !contains(&self.roots, selected)
        {
            self.selected = None;
        }
        cx.notify();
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

    pub fn set_expanded(&mut self, id: T, expanded: bool, cx: &mut Context<Self>) {
        let changed = if expanded { self.expanded.insert(id.clone()) } else { self.expanded.remove(&id) };
        if !changed {
            return;
        }
        if self.smart_expander {
            let children: Vec<TreeNode<T>> = find(&self.roots, &id).map(|node| node.children.clone()).unwrap_or_default();
            if expanded {
                if let [only] = children.as_slice()
                    && !only.leaf
                {
                    self.set_expanded(only.id.clone(), true, cx);
                }
            } else {
                let open: Vec<T> =
                    children.iter().filter(|child| self.expanded.contains(&child.id)).map(|child| child.id.clone()).collect();
                for child in open {
                    self.set_expanded(child, false, cx);
                }
            }
        }
        self.rebuild_rows();
        cx.emit(TreeEvent::ExpansionChanged(id));
        cx.notify();
    }

    pub fn toggle(&mut self, id: &T, cx: &mut Context<Self>) {
        let expanded = self.expanded.contains(id);
        self.set_expanded(id.clone(), !expanded, cx);
    }

    /// Expands nodes without reporting each (the owner's initial state, `TreeUtil.expandAll`).
    pub fn expand_all_of(&mut self, ids: impl IntoIterator<Item = T>, cx: &mut Context<Self>) {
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
        self.expanded = expanded;
        self.rebuild_rows();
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

    /// The scroll pane's range, shared with its scroll bar.
    pub fn scroll_range(&self, cx: &App) -> std::rc::Rc<std::cell::Cell<ScrollRange>> {
        self.scrollbar.read(cx).range()
    }

    /// Every node collapsed (`CollapseAllAction`).
    pub fn collapse_all(&mut self, cx: &mut Context<Self>) {
        self.expanded.clear();
        self.rebuild_rows();
        cx.notify();
    }

    /// TreeUtil.collapseAll(strict=false, keepSelectionLevel=1). With a single
    /// top-level node, keep it open and normalize the selection to its first child level.
    pub fn collapse_to_top(&mut self, cx: &mut Context<Self>) {
        if self.rows.len() <= 1 {
            return;
        }
        let keep_root = self.roots.len() == 1;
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

    /// The selected rows in their order (`getSelectionPaths`), the lead among them.
    pub fn selection(&self) -> Vec<&T> {
        self.rows.iter().map(|row| &row.id).filter(|id| self.selected.as_ref() == Some(*id) || self.also_selected.contains(id)).collect()
    }

    fn is_selected(&self, id: &T) -> bool {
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
    /// with the row before and the one after it (`ScrollingUtil.ROW_PADDING`) in view.
    pub fn select_path(&mut self, id: T, cx: &mut Context<Self>) {
        self.set_selected(Some(id), false, cx);
        let Some(index) = self.selected_index() else { return };
        let row_height = f32::from(self.layout.row_height);
        let handle = self.scroll_handle.0.borrow().base_handle.clone();
        let (top, height) = (-f32::from(handle.offset().y), f32::from(handle.bounds().size.height));
        let row_top = self.layout.inset_top + index as f32 * row_height;
        let row_bottom = row_top + row_height;
        if height <= 0. || row_bottom <= top || row_top >= top + height {
            self.center_row = Some(index);
        } else if row_top - row_height < top {
            self.scroll_handle.scroll_to_item(index.saturating_sub(1), ScrollStrategy::Nearest);
        } else {
            self.scroll_handle.scroll_to_item((index + 1).min(self.rows.len() - 1), ScrollStrategy::Nearest);
        }
    }

    /// `select_path` in a view that hasn't shown yet, which has no visible row.
    pub fn select_path_centered(&mut self, id: T, cx: &mut Context<Self>) {
        self.set_selected(Some(id), false, cx);
        self.center_row = self.selected_index();
        cx.notify();
    }

    /// `TreeUtil.showRowCentered`: scrolls to the rows from half a view's rows above the row, as many
    /// as the view shows (`scrollRectToVisible`: no further than it takes).
    fn show_centered(&mut self, index: usize) {
        let base = self.scroll_handle.0.borrow().base_handle.clone();
        let (row_height, inset) = (self.layout.row_height, self.layout.inset_top);
        let last = self.rows.len().saturating_sub(1);
        let scroll = -f32::from(base.offset().y);
        let row_at = |y: f32| (((y - inset) / row_height).max(0.) as usize).min(last);
        let visible = row_at(scroll + self.view_height) - row_at(scroll) + 1;
        let top = index.saturating_sub((visible - 1) / 2);
        let bottom = (index + visible - 1).saturating_sub((visible - 1) / 2).min(last);
        let (top, bottom) = (inset + top as f32 * row_height, inset + (bottom + 1) as f32 * row_height);
        let target = if top < scroll { top } else { scroll.max(bottom - self.view_height).min(top.max(scroll)) };
        base.set_offset(gpui::point(base.offset().x, px(-target)));
    }

    /// Selects a node, scrolling to it when asked: a click selects without scrolling
    /// (`BasicTreeUI.selectPathForEvent`; `Tree.onPathSelected` scrolls only sideways), so a row
    /// cut off at the view's edge stays where it is.
    fn set_selected(&mut self, id: Option<T>, reveal: bool, cx: &mut Context<Self>) {
        self.anchor = id.clone();
        if self.selected == id && self.also_selected.is_empty() {
            return;
        }
        self.also_selected.clear();
        self.selected = id.clone();
        if reveal && let Some(index) = self.selected_index() {
            self.scroll_handle.scroll_to_item(index, ScrollStrategy::Nearest);
        }
        cx.emit(TreeEvent::SelectionChanged(id));
        cx.notify();
    }

    /// Selects nodes (`JTree.setSelectionPaths`, which expands their ancestors while
    /// `expandsSelectedPaths`), the last one the lead and the anchor; nodes the tree doesn't
    /// hold are left out.
    pub fn select_many(&mut self, ids: Vec<T>, cx: &mut Context<Self>) {
        fn path_to<T: Clone + PartialEq>(nodes: &[TreeNode<T>], id: &T, path: &mut Vec<T>) -> bool {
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
        let mut found = Vec::new();
        for id in ids {
            let mut ancestors = Vec::new();
            if path_to(&self.roots, &id, &mut ancestors) {
                self.expanded.extend(ancestors);
                found.push(id);
            }
        }
        self.rebuild_rows();
        self.selected = found.pop();
        self.also_selected = found;
        self.anchor = self.selected.clone();
        cx.emit(TreeEvent::SelectionChanged(self.selected.clone()));
        cx.notify();
    }

    /// Where a popup for the selection shows (`JBPopupFactory.guessBestPopupLocation`): 2 pixels
    /// into the selected row's renderer and a pixel above its bottom, in window coordinates.
    pub fn popup_location(&self) -> Option<Point<Pixels>> {
        let index = self.selected_index()?;
        let row = &self.rows[index];
        let base = self.scroll_handle.0.borrow().base_handle.clone();
        let scroll = f32::from(base.offset().y);
        let x = self.layout().renderer_x(row.depth) + 2.;
        let y = self.layout.inset_top + (index + 1) as f32 * self.layout.row_height - 1. + scroll;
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
        walk(&self.roots, 1, &self.expanded, &mut rows);
        self.measured = None;
        self.rows = rows;
        self.rows_generation += 1;
    }

    fn select_index(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.get(index.min(self.rows.len().saturating_sub(1))) {
            let id = row.id.clone();
            if self.actionable(row) && !self.popup && self.selected.as_ref() != Some(&id) {
                cx.emit(AutoScrollToSource { id: id.clone(), clicked: false });
            }
            self.select(Some(id), cx);
        }
    }

    /// The next row that can be selected, down or up from `from`; a popup's tree cycles round
    /// (`TreeAction` skipping separators, `ScrollingUtil` cycling).
    fn step_from(&self, from: Option<usize>, down: bool) -> Option<usize> {
        let count = self.rows.len();
        if count == 0 {
            return None;
        }
        let mut index = from;
        for _ in 0..count {
            let next = match (index, down) {
                (None, true) => 0,
                (None, false) => count - 1,
                (Some(i), true) if i + 1 < count => i + 1,
                (Some(_), true) if self.popup => 0,
                (Some(i), true) => return from.filter(|_| i + 1 >= count),
                (Some(0), false) if self.popup => count - 1,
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
        if self.search_navigate("down", cx) {
            return;
        }
        if let Some(next) = self.step_from(self.selected_index(), true) {
            self.select_index(next, cx);
        }
    }

    fn select_previous(&mut self, _: &SelectPrevious, _: &mut Window, cx: &mut Context<Self>) {
        if self.search_navigate("up", cx) {
            return;
        }
        if let Some(previous) = self.step_from(self.selected_index(), false) {
            self.select_index(previous, cx);
        }
    }

    fn select_first(&mut self, _: &SelectFirst, _: &mut Window, cx: &mut Context<Self>) {
        if self.search_navigate("home", cx) {
            return;
        }
        self.select_index(0, cx);
    }

    fn select_last(&mut self, _: &SelectLast, _: &mut Window, cx: &mut Context<Self>) {
        if self.search_navigate("end", cx) {
            return;
        }
        self.select_index(self.rows.len().saturating_sub(1), cx);
    }

    /// The speed search's Up, Down, Home and End while the popup shows (its key listener takes
    /// them before the tree's input map): the previous, next, first or last match. Whether it did.
    fn search_navigate(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(text) = self.speed_search.as_ref().map(|popup| popup.text().to_owned()) else { return false };
        let found = match key {
            "up" => self.find_next_element(&text, false, cx),
            "down" => self.find_next_element(&text, true, cx),
            "home" => self.find_edge_element(&text, true, cx),
            _ => self.find_edge_element(&text, false, cx),
        };
        self.update_search_selection(found, cx);
        true
    }

    /// Escape while the popup shows hides it (`hidePopup`), and goes no further.
    fn speed_search_escape(&mut self, _: &SpeedSearchEscape, _: &mut Window, cx: &mut Context<Self>) {
        if self.speed_search.is_some() {
            self.hide_search(cx);
        } else {
            cx.propagate();
        }
    }

    /// A plain Backspace: the pattern's last character while the popup shows; nothing otherwise in
    /// a tree with a speed search, which keeps the key from the keymap.
    fn speed_search_backspace(&mut self, _: &SpeedSearchBackspace, _: &mut Window, cx: &mut Context<Self>) {
        if self.search_text.is_none() {
            return cx.propagate();
        }
        if let Some(popup) = &mut self.speed_search
            && popup.backspace()
        {
            self.search_text_changed(cx);
        }
    }

    /// The delete-last-word action, enabled while the popup shows a pattern; the shortcut goes on
    /// (to the keymap's Delete) otherwise.
    fn speed_search_delete_word(&mut self, _: &SpeedSearchDeleteWord, _: &mut Window, cx: &mut Context<Self>) {
        match &mut self.speed_search {
            Some(popup) if !popup.text().is_empty() => {
                if popup.delete_last_word() {
                    self.search_text_changed(cx);
                }
            }
            _ => cx.propagate(),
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
            && let Some(text) = self.speed_search.as_ref().map(|popup| popup.text().trim().to_owned())
        {
            let matching: Vec<usize> = (0..self.rows.len()).filter(|&index| self.row_matches(index, &text, cx)).collect();
            if matching.is_empty() {
                return;
            }
            let selected: Vec<usize> = (0..self.rows.len()).filter(|&index| self.is_selected(&self.rows[index].id)).collect();
            if selected == matching {
                let anchor = self.anchor.clone();
                self.set_selected(anchor, false, cx);
                let found = self.find_element(&text, cx);
                self.update_search_selection(found, cx);
            } else {
                let current = self.find_element(&text, cx).unwrap_or(matching[0]);
                let ids: Vec<T> = matching.iter().map(|&index| self.rows[index].id.clone()).collect();
                let lead = ids[ids.len() - 1].clone();
                self.also_selected = ids.into_iter().filter(|id| *id != lead).collect();
                self.selected = Some(lead);
                self.anchor = Some(self.rows[current].id.clone());
                cx.emit(TreeEvent::SelectionChanged(self.selected.clone()));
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
        self.also_selected = self.rows.iter().map(|row| row.id.clone()).filter(|id| *id != lead).collect();
        self.selected = Some(lead);
        self.anchor = Some(anchor);
        cx.emit(TreeEvent::SelectionChanged(self.selected.clone()));
        cx.notify();
    }

    /// `selectChild`: expands a collapsed node, or moves into an expanded one.
    fn expand_selected(&mut self, _: &ExpandSelected, _: &mut Window, cx: &mut Context<Self>) {
        // `SearchField.processKeyEvent`: Left and Right close the popup and go on.
        self.hide_search(cx);
        let Some(index) = self.selected_index() else { return };
        let row = self.rows[index].clone();
        if row.leaf {
            // A popup's leaf opens (its submenu).
            if self.popup {
                cx.emit(TreeEvent::Opened(row.id));
            }
            return;
        }
        if !row.expanded {
            self.set_expanded(row.id, true, cx);
        } else if self.rows.get(index + 1).is_some_and(|next| next.depth > row.depth) {
            self.select_index(index + 1, cx);
        }
    }

    /// `selectParent`: collapses an expanded node, or moves to the parent.
    fn collapse_selected(&mut self, _: &CollapseSelected, _: &mut Window, cx: &mut Context<Self>) {
        self.hide_search(cx);
        let Some(index) = self.selected_index() else { return };
        let row = self.rows[index].clone();
        if row.expanded {
            self.set_expanded(row.id, false, cx);
        } else if let Some(parent) = self.rows[..index].iter().rposition(|r| r.depth + 1 == row.depth) {
            self.select_index(parent, cx);
        }
    }

    fn activate_selected(&mut self, _: &ActivateSelected, _: &mut Window, cx: &mut Context<Self>) {
        // Enter closes the popup and goes on to the tree.
        self.hide_search(cx);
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
        if self.actionable(&row) {
            cx.emit(TreeEvent::Activated(row.id));
        } else {
            self.toggle(&row.id, cx);
        }
    }

    /// `BasicTreeUI.Handler.mousePressed`: a press on the expand control toggles its node; a press
    /// elsewhere selects the row, and a second press activates it.
    fn mouse_down(&mut self, index: usize, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        let Some(row) = self.rows.get(index).cloned() else { return };
        if self.is_separator(&row.id) {
            return;
        }
        // `BasicTreeUI.selectPathForEvent`: a toggle (the menu shortcut key) or an extension keeps
        // the other rows.
        let toggle = event.modifiers.secondary(cx);
        if self.multiple && !self.popup && (toggle || event.modifiers.shift) {
            let lead = row.id.clone();
            if event.modifiers.shift {
                let from = self.anchor.as_ref().and_then(|anchor| self.rows.iter().position(|r| &r.id == anchor)).unwrap_or(index);
                let (start, end) = (from.min(index), from.max(index));
                self.also_selected = self.rows[start..=end].iter().map(|r| r.id.clone()).filter(|id| *id != lead).collect();
                self.selected = Some(lead.clone());
            } else if self.is_selected(&lead) {
                // A toggled lead hands over to another selected row.
                if self.selected.as_ref() == Some(&lead) {
                    self.selected = self.also_selected.pop();
                } else {
                    self.also_selected.retain(|id| *id != lead);
                }
            } else {
                if let Some(previous) = self.selected.take() {
                    self.also_selected.push(previous);
                }
                self.selected = Some(lead.clone());
                self.anchor = Some(lead.clone());
            }
            cx.emit(TreeEvent::SelectionChanged(self.selected.clone()));
            cx.notify();
            return;
        }
        self.set_selected(Some(row.id.clone()), false, cx);
        if self.popup {
            // `toggleClickCount` 1: a node toggles, a leaf is chosen.
            if row.leaf {
                cx.emit(TreeEvent::Activated(row.id));
            } else {
                self.toggle(&row.id, cx);
            }
        } else {
            let single = !self.actionable(&row) && self.single_click_dirs;
            if self.double_click_any_row {
                if event.click_count == 2 {
                    cx.emit(TreeEvent::Activated(row.id));
                }
            } else if event.click_count == if single { 1 } else { 2 } {
                self.activate(index, cx);
            }
        }
    }

    /// `Tree.processMouseEvent`: a right click selects its row unless that row is selected, then
    /// the popup shows.
    fn right_mouse_down(&mut self, index: Option<usize>, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        let id = index.and_then(|index| self.rows.get(index)).map(|row| row.id.clone());
        if id.as_ref().is_some_and(|id| !self.is_selected(id)) {
            self.set_selected(id.clone(), false, cx);
        }
        cx.emit(TreeEvent::ContextMenu { id, position: event.position });
    }

    /// `AbstractExpandableItemsHandler.handleMouseEvent`: the hovered row becomes the key.
    fn row_hovered(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.focus_handle.is_focused(window);
        self.expandable.mouse_key(self.hovered.clone(), focused, |this| &mut this.expandable, Self::expanded_details, window, cx);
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
        if self.style != TreeStyle::Default {
            return None;
        }
        let row = self.rows[index].clone();
        let layout = self.layout();
        let renderer_x = layout.renderer_x(row.depth);
        let item = crate::expandable_items::ExpandedItem {
            cell: gpui::Bounds::new(
                gpui::point(bounds.origin.x + px(renderer_x), bounds.origin.y),
                gpui::size(px(width(&row, window, cx)), px(layout.row_height)),
            ),
            visible_right: view_right,
            arc: 2. * f32::from(tree::selection_radius(cx.theme())),
            inset_right: 0.,
        };
        let theme = cx.theme();
        let focused = crate::popup_window::has_focus(&self.focus_handle, window) || self.always_focused;
        let selected = self.is_selected(&row.id);
        let hovered = self.hovered.as_ref() == Some(&row.id);
        // `DefaultTreeUI.setBackground`: the selection's, the hover's, or the tree's.
        let background = if selected {
            tree::selection_background(theme, focused)
        } else if self.hover_painting && hovered {
            tree::hover_background(theme)
        } else {
            crate::current_theme::tool_window::background(theme)
        };
        let state = CellState {
            index,
            depth: row.depth,
            leaf: row.leaf,
            expanded: row.expanded,
            selected,
            focused,
            lead: self.selected.as_ref() == Some(&row.id),
            speed_search: self.speed_search.as_ref().and(self.search_matcher.as_ref()).map(|(_, matcher)| matcher.clone()),
            hovered,
            row_height: layout.row_height,
        };
        // The renderer reads the cell here, in the tree's window; the hint only paints it.
        let painter = (self.renderer.clone())(&row, state, window, cx);
        Some(crate::expandable_items::ExpandableDetails { item, background, painter })
    }

    fn render_row(&self, index: usize, focused: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let row = self.rows[index].clone();
        let layout = self.layout();
        let height = layout.row_height;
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
        let selected = self.is_selected(&row.id);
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
            speed_search: self.speed_search.as_ref().and(self.search_matcher.as_ref()).map(|(_, matcher)| matcher.clone()),
            hovered,
            row_height: height,
        };
        // `DefaultTreeUI.getBackground`: the selection, or the hover where the tree paints it.
        let background = if selected {
            Some(tree::selection_background(theme, focused))
        } else if hovered && self.hover_painting {
            Some(tree::hover_background(theme))
        } else {
            None
        };
        let renderer_x = match self.style {
            TreeStyle::Default => layout.renderer_x(row.depth),
            TreeStyle::Wide => 0.,
        };
        // `RenderingHelper`: the selection is laid against the visible part of the tree, and
        // reaches past it to the renderer's end while the tree scrolls sideways
        // (`isShrinkingSelectionDisabled`).
        // The row with a hint isn't shrunk (`isRendererShrinkingDisabled`).
        let unshrunk = self.shrinks && self.expandable.expanded() == Some(&row.id);
        let view = match self.view_right.filter(|_| unshrunk) {
            Some(right) => Some((0., f32::from(right - self.origin.x))),
            None => self.view_bounds(),
        };
        let renderer_right = match (&self.cell_width, view) {
            (Some(width), Some(_)) => Some(layout.renderer_x(row.depth) + width(&row, window, cx) + RENDERER_SELECTION_GAP),
            _ => None,
        };
        let cell_width = self.cell_width.as_ref().filter(|_| unshrunk).map(|width| width(&row, window, cx));
        let renderer = self.renderer.clone();
        let cell = renderer(&row, state, window, cx)(window, cx);
        let theme = cx.theme();
        let radius = tree::selection_radius(theme);
        let hover_id = row.id.clone();
        let chevron_id = row.id.clone();
        div()
            .id(("tree-row", index))
            .when(self.drag_rows, |d| {
                let target = row.id.clone();
                d.on_drag(DragRow(row.id.clone()), |_, _, _, cx| cx.new(|_| RowImage)).on_drop(cx.listener(
                    move |_, source: &DragRow<T>, _, cx| {
                        if source.0 != target {
                            cx.emit(TreeDrop(source.0.clone(), target.clone()));
                        }
                    },
                ))
            })
            .relative()
            .h(px(height))
            .w_full()
            .when_some(self.content_width, |row, width| row.min_w(px(width)))
            .when_some(self.row_background.as_ref().and_then(|color| color(&row.id, cx)), |row, color| row.bg(color))
            .when_some(background, |row_element, background| match self.style {
                // The rounded selection from the tree's sides less the offset, or from the control or
                // renderer where that starts further left (`left = min(x + offset, insets.left +
                // control or renderer offset)`).
                TreeStyle::Default => {
                    let start = if row.leaf { layout.renderer_x(row.depth) } else { layout.control_x(row.depth) };
                    let selection = div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .when(!joined_top, |d| d.rounded_tl(radius).rounded_tr(radius))
                        .when(!joined_bottom, |d| d.rounded_bl(radius).rounded_br(radius))
                        .bg(background);
                    match (view, renderer_right) {
                        (Some((view_x, view_width)), Some(renderer_right)) => {
                            let left = (view_x + HORIZONTAL_SELECTION_OFFSET).min(start);
                            let right = (view_x + view_width - HORIZONTAL_SELECTION_OFFSET).max(renderer_right);
                            row_element.child(selection.left(px(left)).w(px((right - left).max(0.))))
                        }
                        _ => row_element
                            .child(selection.left(px(HORIZONTAL_SELECTION_OFFSET.min(start))).right(px(HORIZONTAL_SELECTION_OFFSET))),
                    }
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
                    .when(row.expanded && offset > 0., |e| e.child(line(row.depth, offset)))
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
            .when(self.style == TreeStyle::Default && !row.leaf && custom_control.is_none(), |row_element| {
                let path = if row.expanded { general::CHEVRON_DOWN } else { general::CHEVRON_RIGHT };
                row_element.child(
                    div()
                        .id(("tree-control", index))
                        .absolute()
                        .left(px(layout.control_x(row.depth)))
                        .top(px(((height as i32 - CONTROL_WIDTH) / 2) as f32))
                        .size(px(CONTROL_WIDTH as f32))
                        .child(icon(path))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                window.focus(&this.focus_handle, cx);
                                this.toggle(&chevron_id, cx);
                            }),
                        ),
                )
            })
            .child(
                div()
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
            // Where the key row is, for its hint.
            .children(self.expandable.bounds_recorder(&row.id))
            // The tree's hover is the mouse's (`TreeHoverListener`): a key press leaves it.
            .hover_listener_mode(gpui::HoverListenerMode::InputModalityIndependent)
            // `handleMouseEvent` on each move: a key the hint dropped comes back.
            .on_mouse_move({
                let id = hover_id.clone();
                cx.listener(move |this, _: &gpui::MouseMoveEvent, window, cx| {
                    let focused = this.focus_handle.is_focused(window);
                    this.expandable.mouse_key(Some(id.clone()), focused, |this| &mut this.expandable, Self::expanded_details, window, cx);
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
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.right_mouse_down(Some(index), event, window, cx)
                }),
            )
            .into_any_element()
    }
}

fn contains<T: PartialEq>(nodes: &[TreeNode<T>], id: &T) -> bool {
    find(nodes, id).is_some()
}

fn find<'a, T: PartialEq>(nodes: &'a [TreeNode<T>], id: &T) -> Option<&'a TreeNode<T>> {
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
            crate::popup_window::contains_focus(&self.focus_handle, window, cx)
        };
        let theme = cx.theme();
        let foreground = tree::foreground(theme);
        let appearance = cx.try_global::<TreeAppearance>().copied().unwrap_or_default();
        if self.appearance != appearance {
            self.appearance = appearance;
            self.measured = None;
        }
        let layout = self.layout();
        // The scroll pane: the range the list laid out, for the overlay scroll bar.
        let range = self.scrollbar.read(cx).range();
        let horizontal_range = self.horizontal_scrollbar.read(cx).range();
        let widest = self.widest_row(window, cx);
        // `HORIZONTAL_SCROLLBAR_NEVER` for a tree that shrinks its rows.
        self.content_width = widest.filter(|_| !self.shrinks).map(|(_, width)| width);
        let content_width = self.content_width;
        let handle = self.scroll_handle.clone();
        let scrollbar = self.scrollbar.clone();
        let horizontal_scrollbar = self.horizontal_scrollbar.clone();
        // Opaque scroll bars take their room from the viewport (`JBScrollPane.Layout`).
        let bar_room = if self.scrollbar.read(cx).takes_space(cx) { scrollbar::THICKNESS } else { px(0.) };
        let horizontal_room = if self.horizontal_scrollbar.read(cx).takes_space(cx) { scrollbar::THICKNESS } else { px(0.) };
        let shows = |bar: &Entity<Scrollbar>| {
            let range = bar.read(cx).range().get();
            range.content > range.viewport
        };
        let (vertical_shows, horizontal_shows) = (shows(&self.scrollbar), shows(&self.horizontal_scrollbar));
        let empty = self.rows.is_empty();
        let this = cx.weak_entity();
        // A tree with a speed search takes typed text and input methods' text while it has the focus.
        let input_entity = self.search_text.is_some().then(|| cx.entity());
        let input_focus = self.focus_handle.clone();
        let status = self.empty_text.clone().filter(|_| empty).map(|text| crate::status_text::status_text(text, size, true, window, cx));
        div()
            .id("tree")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .key_context(KEY_CONTEXT)
            .on_key_down(cx.listener(Self::search_key))
            .on_action(cx.listener(Self::search_action))
            // `manageSearchPopup`: the popup in the window's popup layer at the view's top left,
            // its height above it, no higher than the window's content (`moveSearchPopup`).
            .children(self.speed_search.as_ref().map(|popup| {
                let height = popup.size(window, cx).height;
                let top = (self.origin.y - px(height)).max(px(crate::dialog::content_top(window)));
                self.search_popup_origin = gpui::point(self.origin.x, top);
                gpui::deferred(gpui::anchored().position(gpui::point(self.origin.x, top)).child(popup.render(window, cx))).with_priority(1)
            }))
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::select_previous))
            .on_action(cx.listener(Self::select_first))
            .on_action(cx.listener(Self::select_last))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::speed_search_escape))
            .on_action(cx.listener(Self::speed_search_backspace))
            .on_action(cx.listener(Self::speed_search_delete_word))
            .on_action(cx.listener(Self::expand_selected))
            .on_action(cx.listener(Self::collapse_selected))
            .on_action(cx.listener(Self::activate_selected))
            .on_mouse_move(move |_, _, cx| {
                scrollbar.update(cx, |bar, cx| bar.pane_mouse_moved(cx));
                horizontal_scrollbar.update(cx, |bar, cx| bar.pane_mouse_moved(cx));
            })
            // A right click below the rows.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| this.right_mouse_down(None, event, window, cx)),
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
                .track_scroll(&self.scroll_handle)
                .when_some(widest, |list, (index, _)| {
                    list.with_horizontal_sizing_behavior(gpui::ListHorizontalSizingBehavior::Unconstrained)
                        .with_width_from_item(Some(index))
                })
                .pt(px(layout.inset_top))
                .pb(px(layout.inset_bottom + layout.additional_height(size.height)))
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
                    move |bounds, _, cx| {
                        this.update(cx, |tree, cx| {
                            tree.origin = bounds.origin;
                            tree.view_height = f32::from(bounds.size.height);
                            if tree.view_height > 0.
                                && let Some(index) = tree.center_row.take()
                            {
                                tree.show_centered(index);
                                cx.notify();
                            }
                            tree.view_right = Some(bounds.right() - bar_room);
                        })
                        .ok();
                    },
                    move |bounds, _, window, cx| {
                        if let Some(entity) = &input_entity {
                            window.handle_input(&input_focus, ElementInputHandler::new(bounds, entity.clone()), cx);
                        }
                        let base = handle.0.borrow().base_handle.clone();
                        let viewport = bounds.size.height - horizontal_room;
                        range.set(ScrollRange { content: viewport + base.max_offset().y, viewport, offset: -base.offset().y });
                        let viewport = bounds.size.width - bar_room;
                        let content = content_width.map_or(viewport, |width| viewport.max(px(width)));
                        horizontal_range.set(ScrollRange { content, viewport, offset: -base.offset().x });
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            // `StatusText`, over the empty tree.
            .children(status)
            // While both bars show, the vertical one stops above the horizontal one, which
            // leaves the corner between them.
            .child(scrollbar::overlay(&self.scrollbar, Axis::Vertical, false).bottom(if horizontal_shows {
                scrollbar::THICKNESS
            } else {
                px(0.)
            }))
            .child(scrollbar::overlay(&self.horizontal_scrollbar, Axis::Horizontal, vertical_shows))
    }
}

/// The speed search's input handling (`SpeedSearchBase.processKeyEvent` for typed characters,
/// `processInputMethodEvent` for input methods): the pattern is the text, its caret at the end.
impl<T: TreeId> EntityInputHandler for Tree<T> {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let text = self.speed_search.as_ref().map(|popup| popup.text().to_owned()).unwrap_or_default();
        let (start, end) = (utf16_to_byte(&text, range.start), utf16_to_byte(&text, range.end));
        *adjusted = Some(byte_to_utf16(&text, start)..byte_to_utf16(&text, end));
        Some(text[start..end].to_owned())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let end = self.speed_search.as_ref().map_or(0, |popup| byte_to_utf16(popup.text(), popup.text().len()));
        Some(UTF16Selection { range: end..end, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let popup = self.speed_search.as_ref()?;
        let range = popup.marked_range()?;
        Some(byte_to_utf16(popup.text(), range.start)..byte_to_utf16(popup.text(), range.end))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        if let Some(popup) = &mut self.speed_search {
            popup.unmark();
        }
    }

    /// Typed or committed text: into the pattern while the popup shows; otherwise a letter, digit
    /// or punctuation mark opens it (`processKeyEvent`), as does text an input method commits from
    /// a composition (`processInputMethodEvent`: anything but a space).
    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.search_text.is_none() || text.is_empty() {
            return;
        }
        match &mut self.speed_search {
            Some(popup) => {
                popup.compose(text, false);
                self.search_text_changed(cx);
            }
            None => {
                if text.chars().next().is_some_and(crate::speed_search::starts_search) {
                    self.start_search(text, window, cx);
                }
            }
        }
    }

    /// Text an input method is composing: in the pattern, underlined, and matched as typed; a
    /// composition that doesn't start with a space opens the popup.
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.search_text.is_none() {
            return;
        }
        if self.speed_search.is_none() {
            if text.is_empty() || text.starts_with(' ') {
                return;
            }
            self.start_search("", window, cx);
        }
        if let Some(popup) = &mut self.speed_search {
            popup.compose(text, true);
            self.search_text_changed(cx);
        }
    }

    /// The caret's place in the popup's field, for the input method's candidate window.
    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let popup = self.speed_search.as_ref()?;
        let byte = utf16_to_byte(popup.text(), range.start);
        let (start, x) = popup.text_x(byte, window, cx);
        let height = popup.size(window, cx).height;
        let origin = self.search_popup_origin;
        Some(Bounds::new(gpui::point(origin.x + px(start + x), origin.y), gpui::size(px(1.), px(height))))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

fn byte_to_utf16(text: &str, byte: usize) -> usize {
    text[..byte.min(text.len())].chars().map(char::len_utf16).sum()
}

fn utf16_to_byte(text: &str, utf16: usize) -> usize {
    let mut units = 0;
    for (byte, ch) in text.char_indices() {
        if units >= utf16 {
            return byte;
        }
        units += ch.len_utf16();
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
