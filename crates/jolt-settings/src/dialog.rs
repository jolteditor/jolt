// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/options/newEditor/SettingsEditor.java
// - platform/platform-impl/src/com/intellij/openapi/options/newEditor/SettingsTreeView.java
// - platform/platform-impl/src/com/intellij/openapi/options/newEditor/ConfigurableEditorBanner.java
// - platform/platform-impl/src/com/intellij/openapi/options/newEditor/SettingsDialog.java

//! The Settings dialog: the page tree with its search field at the left, the selected page with
//! its breadcrumb banner at the right, and the dialog buttons below.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement,
    KeyBinding, MouseButton, MouseDownEvent, NavigationDirection, ParentElement, Pixels, Point, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled, Subscription, WeakEntity, Window, actions, canvas, div, point, prelude::FluentBuilder as _,
    px,
};
use jolt_ui::action_toolbar::ActionToolbar;
use jolt_ui::breadcrumbs::{Breadcrumbs, Crumb};
use jolt_ui::button::Button;
use jolt_ui::dialog::{ConfirmDialog, DialogPlace, FocusNextComponent, FocusPreviousComponent};
use jolt_ui::field_extensions::Extension;
use jolt_ui::form::BorderedField;
use jolt_ui::gradient_viewport::GradientEdges;
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::help_topics::HelpTopics;
use jolt_ui::link_label::{ACTION_FOCUS_INSET, LinkLabel};
use jolt_ui::popup_menu::{ActionTexts, ContextMenu, MenuEntry, MenuItem};
use jolt_ui::scrollbar::{self, Scrollbar};
use jolt_ui::search_history::SearchHistory;
use jolt_ui::splitter::Splitter;
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_ui::tree::{CellState, Tree, TreeEvent, TreeLayout, TreeNode, TreeRow, TreeStyle};
use jolt_ui::{ActionButton, ActiveTheme, FontMetrics, PerformAction, icon};

use crate::storage::AppProperties;

use crate::pages::Page;
use crate::registry::{self, SettingsNode, help_topic};
use crate::spotlight::Spotlight;

pub const TITLE: &str = "Settings";
/// `SearchableOptionsRegistrar.SETTINGS_GROUP_SEPARATOR`.
pub(crate) const SETTINGS_GROUP_SEPARATOR: &str = " | ";
/// `SettingsNonModalDialog`'s initial size: the whole window, the title bar included.
pub const WIDTH: Pixels = px(900.);
pub const HEIGHT: Pixels = px(700.);
/// `SettingsNonModalDialog.DIMENSION_KEY`.
pub(crate) const DIMENSION_KEY: &str = "SettingsEditor";

/// `SettingsTreeView`: rows sized by their renderer, a 21 pixel label inside an `empty(2, 10)`
/// border; each level 16 pixels in from a 3 pixel margin; the node icon (the chevron, or an
/// empty 16 pixel icon) then a 4 pixel gap and the text, whose label has its own 1 pixel border.
const ROW_HEIGHT: f32 = 25.;
const LABEL_HEIGHT: i32 = 21;
/// How far the tree and a page fade below their top (`GradientViewport`'s insets).
const FADING: f32 = 5.;
const MARGIN: f32 = 3.;
const INDENT: f32 = 16.;
const RENDERER_INSET: f32 = 10.;
const ICON_GAP: f32 = 4.;
/// `SettingsTreeView` caps the width a row asks of the left panel.
const MAX_ROW_WIDTH: f32 = 300.;
/// The splitter's proportion (`SettingsEditor.SPLITTER_PROPORTION`) and its default.
const PROPORTION_KEY: &str = "settings.editor.splitter.proportion";
/// `SettingsSearch`.
const SEARCH_HISTORY_KEY: &str = "SettingsSearchHistory";
const PROPORTION: f32 = 0.2;
/// The least width of the banner with its history buttons.
const BANNER_MIN_WIDTH: f32 = 74.;
/// The search panel's border above the tree (`SettingsEditor`: `empty(7, 5, 6, 5)`), around the
/// search field.
const SEARCH_PANEL_TOP: f32 = 7.;
const SEARCH_PANEL_SIDE: f32 = 5.;
const SEARCH_PANEL_BOTTOM: f32 = 6.;
fn search_strip(cx: &App) -> f32 {
    SEARCH_PANEL_TOP + jolt_ui::form::field_height(cx) + SEARCH_PANEL_BOTTOM
}
/// The banner (`empty(5, 6, 6, 10)` around 23 pixel breadcrumbs), at least as tall as its toolbar of three buttons.
const BANNER_HEIGHT: f32 = 34.;
/// The button panel's border (`empty(8, 12)`), around the buttons under a one pixel line.
const BUTTON_PANEL_Y: f32 = 8.;
/// A page's border (`ConfigurableCardPanel`): (11, 16, 16, 16).
const PAGE_TOP: f32 = 11.;
const PAGE_SIDE: f32 = 16.;
/// `ConfigurablesListPanel`: the links under a group's description, indented as a check box's
/// text (`SpacingConfiguration.horizontalIndent`), 4 pixels apart, 11 below the description.
const LINK_INDENT: f32 = 24.;
const LINK_GAP: f32 = 4.;
const DESCRIPTION_GAP: f32 = 11.;
/// The page shown first (`SettingsEditor`): Appearance.
const FIRST_PAGE: &str = "preferences.lookFeel";

actions!(settings, [Cancel]);

/// The dialog's key bindings: Escape and Enter on the window (the tree has the shared tree's).
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", Cancel, Some("SettingsDialog")),
        KeyBinding::new("enter", ConfirmDialog, Some("SettingsDialog")),
        // macOS (`RootPane.defaultButtonWindowKeyBindings`): Ctrl+Enter and Cmd+Enter too.
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-enter", ConfirmDialog, Some("SettingsDialog")),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-enter", ConfirmDialog, Some("SettingsDialog")),
        KeyBinding::new("tab", FocusNextComponent, Some("SettingsDialog")),
        KeyBinding::new("shift-tab", FocusPreviousComponent, Some("SettingsDialog")),
        // Swing's other keys for them, for a component that takes Tab itself, such as a table.
        KeyBinding::new("ctrl-tab", FocusNextComponent, Some("SettingsDialog")),
        KeyBinding::new("ctrl-shift-tab", FocusPreviousComponent, Some("SettingsDialog")),
    ]);
    crate::patterns_panel::bind_keys(cx);
    jolt_ui::tree::bind_keys(cx);
    jolt_ui::table::bind_keys(cx);
}

/// The page the dialog showed last, which it opens on next time.
pub(crate) struct LastPage(pub(crate) &'static str);

impl gpui::Global for LastPage {}

/// A visible row of the tree.
pub(crate) struct Row {
    pub id: &'static str,
    pub name: SharedString,
    pub depth: usize,
    pub project_level: bool,
}

pub struct SettingsDialog {
    /// What keeps the window's place.
    place: Option<DialogPlace>,
    /// Whether it blocks the other windows (`SettingsDialog` rather than `SettingsNonModalDialog`).
    is_modal: bool,
    tree: Vec<SettingsNode>,
    /// The tree (`SettingsTreeView.MyTree`), and its expansion from before a filter expanded
    /// everything.
    tree_view: Entity<Tree<&'static str>>,
    unfiltered_expansion: Option<HashSet<&'static str>>,
    selected: &'static str,
    /// The page that couldn't be applied, and why.
    error: Option<(&'static str, SharedString)>,
    /// Pages visited, for the banner's back and forward buttons (`History`).
    history: Vec<&'static str>,
    history_index: usize,
    search: Entity<TextField>,
    search_history: Entity<SearchHistory>,
    focus_handle: FocusHandle,
    /// The left panel's minimum width, which grows as rows wider than it are painted
    /// (`SettingsTreeView` raises the tree's minimum for each row it renders).
    tree_min_width: f32,
    /// The left panel's share of the width.
    proportion: f32,
    /// The pages shown so far (`ConfigurableEditor` builds them lazily and keeps them).
    pages: HashMap<&'static str, Page>,
    /// The settings search's index, and the pages the filter finds by their options
    /// (`ConfigurableHit.contentHits`), with the filter they are for.
    search_index: crate::search::SearchIndex,
    /// Whether the spotlight may still scroll the page to its first option, until it has once
    /// (`SpotlightPainter.DO_NOT_SCROLL`, cleared when another page shows).
    spotlight_scrolls: Rc<std::cell::Cell<bool>>,
    /// The filter the spotlight follows: the search's, 200 milliseconds after it last changed
    /// (`SpotlightPainter.updateLater`), with a count of the changes to tell the last one.
    spotlight_filter: String,
    /// What each page looked for last (`configurableOption`).
    searched: HashMap<&'static str, String>,
    filter_changes: usize,
    content_hits: (String, HashSet<&'static str>),
    /// The page's scroll pane and its bar.
    page_scroll: ScrollHandle,
    page_scrollbar: Entity<Scrollbar>,
    page_horizontal_scrollbar: Entity<Scrollbar>,
    /// The menu of a page in the tree or in the banner's path.
    menu: ContextMenu,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for SettingsDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl SettingsDialog {
    pub(crate) fn focus_tree(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.tree_view.focus_handle(cx), cx);
    }

    pub fn new(place: Option<DialogPlace>, is_modal: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let tree = registry::build_tree(&registry::bundles());
        let search = cx.new(|cx| {
            let mut field = TextField::new(cx);
            // The tree's selection moves on Up and Down.
            field.claim_keys(&["up", "down"]);
            field
        });
        let subscriptions = vec![cx.subscribe(&search, |this, _, _: &TextFieldEvent, cx| this.filter_changed(cx))];
        let search_history = crate::storage::search_history(&search, SEARCH_HISTORY_KEY, cx);
        let page_scroll = ScrollHandle::new();
        let tree_view = cx.new(|cx| {
            // The rows are `SettingsTree.rowHeight` tall from the tree's top, the selection fills
            // them, and the renderer draws the rest.
            let layout = TreeLayout {
                inset_left: 0.,
                inset_right: 0.,
                inset_top: 0.,
                inset_bottom: 0.,
                row_height: ROW_HEIGHT,
                ..TreeLayout::from_theme(cx)
            };
            Tree::new(layout, |_, _, _, _| jolt_ui::tree::paint_nothing(), cx)
                .style(TreeStyle::Wide)
                .always_focused(true)
                .keeps_rows_around()
        });
        let page_scrollbar = scrollbar::for_handle(&page_scroll, cx);
        let page_horizontal_scrollbar = scrollbar::for_handle_horizontal(&page_scroll, cx);
        let search_index = crate::pages::search_index(cx);
        let mut dialog = Self {
            place,
            is_modal,
            search_index,
            spotlight_scrolls: Rc::new(std::cell::Cell::new(true)),
            spotlight_filter: String::new(),
            searched: HashMap::new(),
            filter_changes: 0,
            content_hits: (String::new(), HashSet::new()),
            tree_view: tree_view.clone(),
            unfiltered_expansion: None,
            page_scroll,
            page_scrollbar,
            page_horizontal_scrollbar,
            tree,
            selected: "",
            history: Vec::new(),
            history_index: 0,
            error: None,
            search,
            search_history,
            focus_handle: cx.focus_handle(),
            tree_min_width: 0.,
            proportion: AppProperties::get(PROPORTION_KEY).and_then(|value| value.as_f64()).map_or(PROPORTION, |value| value as f32),
            pages: HashMap::new(),
            menu: ContextMenu::default(),
            _subscriptions: subscriptions,
        };
        // The tree's renderer reads the dialog; its selection selects pages.
        let dialog_handle = cx.weak_entity();
        let paths = dialog_handle.clone();
        tree_view.update(cx, |tree, cx| {
            // The tree's `TransferHandler.createTransferable`.
            tree.set_copied_text(move |path, cx| {
                let page = path.last().zip(paths.upgrade());
                page.map_or_else(String::new, |(id, dialog)| dialog.read(cx).settings_path(id))
            });
            let dialog = dialog_handle.clone();
            tree.set_header(move |tree, _, cx| group_header(&dialog, tree, cx));
            tree.set_edges(|cx| GradientEdges::top(FADING, cx.theme().color_or("Panel.background", 0x191A1C)));
            tree.set_renderer(
                // The wide style shows no hint: the row's draw takes the element.
                move |row, state, window, cx| jolt_ui::tree::paint_once(render_row(&dialog_handle, row, state, window, cx)),
                cx,
            )
        });
        cx.subscribe(&tree_view, |this, tree, event: &TreeEvent<&'static str>, cx| match event {
            // What is selected now: the event may tell of a selection before that, and selecting it again would never end.
            TreeEvent::SelectionChanged(_) => {
                if let Some(id) = tree.read(cx).selected().copied() {
                    this.select(id, cx);
                }
            }
            TreeEvent::ExpansionChanged(_) => cx.notify(),
            _ => {}
        })
        .detach();
        cx.subscribe_in(&tree_view, window, |this, tree, event: &TreeEvent<&'static str>, window, cx| {
            // `setComponentPopupMenuTo`: under the row.
            if let TreeEvent::ContextMenu { id: Some(id), position } = event {
                let bottom = tree.read(cx).renderer_bounds(id, 0.).map_or(position.y, |row| row.bottom());
                this.show_path_menu(id, point(position.x, bottom), window, cx);
            }
        })
        .detach();
        dialog.sync_tree(cx);
        // The page shown last (`settings.editor.selected.configurable`), else Appearance.
        let last = cx.try_global::<LastPage>().map(|page| page.0).filter(|id| dialog.node(id).is_some());
        let first = last.unwrap_or(if dialog.node(FIRST_PAGE).is_some() { FIRST_PAGE } else { dialog.tree.first().map_or("", |n| n.id) });
        dialog.select(first, cx);
        dialog
    }

    fn filter(&self, cx: &App) -> String {
        self.search.read(cx).text().trim().to_lowercase()
    }

    pub(crate) fn rows(&self, cx: &App) -> Vec<Row> {
        let filter = self.filter(cx);
        let path = find_by_path(&self.tree, &filter);
        let hits = Hits { filter: &filter, content: &self.content_hits.1, path };
        let mut rows = Vec::new();
        for node in &self.tree {
            self.push_rows(node, 1, &hits, false, &mut rows, cx);
        }
        rows
    }

    /// `SettingsFilter`: with a filter, the nodes whose names contain it (`nameHits`) and
    /// everything under them, the nodes whose options match it (`contentHits`), and their
    /// ancestors, all expanded; otherwise the expanded nodes' children.
    fn push_rows(&self, node: &SettingsNode, depth: usize, hits: &Hits, under_hit: bool, rows: &mut Vec<Row>, cx: &App) {
        let filtering = !hits.filter.is_empty();
        let name_hit = under_hit || hits.name_hit(node);
        if filtering && !name_hit && !hits.content.contains(node.id) && !hits.below(node) {
            return;
        }
        let expanded = !node.children.is_empty() && (filtering || self.tree_view.read(cx).is_expanded(&node.id));
        rows.push(Row { id: node.id, name: node.name.clone().into(), depth, project_level: node.project_level });
        if expanded {
            for child in &node.children {
                self.push_rows(child, depth + 1, hits, filtering && name_hit, rows, cx);
            }
        }
    }

    /// The tree's structure under the filter, as `push_rows` keeps it.
    fn roots(&self, cx: &App) -> Vec<TreeNode<&'static str>> {
        fn node_of(node: &SettingsNode, hits: &Hits, under_hit: bool) -> Option<TreeNode<&'static str>> {
            let filtering = !hits.filter.is_empty();
            let name_hit = under_hit || hits.name_hit(node);
            if filtering && !name_hit && !hits.content.contains(node.id) && !hits.below(node) {
                return None;
            }
            let children = node.children.iter().filter_map(|child| node_of(child, hits, filtering && name_hit)).collect();
            Some(TreeNode { id: node.id, leaf: node.children.is_empty(), children })
        }
        let filter = self.filter(cx);
        let path = find_by_path(&self.tree, &filter);
        let hits = Hits { filter: &filter, content: &self.content_hits.1, path };
        self.tree.iter().filter_map(|node| node_of(node, &hits, false)).collect()
    }

    /// Gives the tree the filtered structure: a filter shows everything it keeps expanded, and
    /// clearing it brings back the expansion from before.
    fn sync_tree(&mut self, cx: &mut Context<Self>) {
        let roots = self.roots(cx);
        let filtering = !self.filter(cx).is_empty();
        let restore = if filtering { None } else { self.unfiltered_expansion.take() };
        let save = filtering && self.unfiltered_expansion.is_none();
        // The selected page's ancestors stay open, so the selection shows (`TreeUtil.selectPath`).
        let path: Vec<&'static str> = self.path(self.selected).iter().map(|node| node.id).collect();
        let ancestors = path[..path.len().saturating_sub(1)].to_vec();
        let saved = self.tree_view.update(cx, |tree, cx| {
            let saved = save.then(|| tree.expanded().clone());
            tree.set_roots(roots, cx);
            if filtering {
                tree.expand_all(cx);
            } else if let Some(expansion) = restore {
                tree.set_expanded_set(expansion, cx);
                tree.expand_all_of(ancestors, cx);
            }
            saved
        });
        if saved.is_some() {
            self.unfiltered_expansion = saved;
        }
    }

    fn filter_changed(&mut self, cx: &mut Context<Self>) {
        let filter = self.filter(cx);
        self.filter_changes += 1;
        let change = self.filter_changes;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(200)).await;
            this.update(cx, |this, cx| {
                if this.filter_changes == change {
                    this.spotlight_filter = this.filter(cx);
                    this.search_page(cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        let inserted = filter.len() > self.content_hits.0.len();
        let path = find_by_path(&self.tree, &filter);
        let content = match path {
            Some(id) => HashSet::from([id]),
            None if filter.is_empty() => HashSet::new(),
            None => self.search_index.pages(&filter).unwrap_or_default(),
        };
        self.content_hits = (filter.clone(), content);
        self.sync_tree(cx);
        let rows = self.rows(cx);
        let hits = Hits { filter: &filter, content: &self.content_hits.1, path };
        // `SettingsFilter.update`: the selection moves when its page is no hit, as text is typed
        // or when the page is filtered out: to the first page found by name, else by its options.
        let selected = self.node(self.selected);
        let is_hit = selected.is_some_and(|node| hits.name_hit(node) || hits.content.contains(node.id));
        let shown = rows.iter().any(|row| row.id == self.selected);
        if !filter.is_empty() && !is_hit && (inserted || !shown) {
            let by_name = rows.iter().find(|row| self.node(row.id).is_some_and(|node| hits.name_hit(node)));
            let by_content =
                || rows.iter().find(|row| hits.content.contains(row.id) && self.node(row.id).is_some_and(|node| !node.is_group));
            if let Some(row) = by_name.or_else(by_content) {
                let id = row.id;
                self.select(id, cx);
            }
        }
        cx.notify();
    }

    /// Has the page shown look for what is searched for, if it was not found by its name (`SpotlightPainter.update`).
    fn search_page(&mut self, cx: &mut Context<Self>) {
        let filter = self.spotlight_filter.clone();
        let by_name = self.node(self.selected).is_some_and(|node| {
            let hits = Hits { filter: &filter, content: &self.content_hits.1, path: find_by_path(&self.tree, &filter) };
            !filter.is_empty() && hits.name_hit(node)
        });
        let before = self.searched.insert(self.selected, filter.clone());
        if !by_name
            && before.unwrap_or_default() != filter
            && let Some(page) = self.pages.get(self.selected)
        {
            page.search(&filter, cx);
        }
    }

    pub(crate) fn node(&self, id: &str) -> Option<&SettingsNode> {
        self.tree.iter().find_map(|node| node.find(id))
    }

    /// `CopySettingsPathAction.createTransferable`: how texts say where a page is.
    fn settings_path(&self, id: &str) -> String {
        // `CommonBundle.settingsActionPath`.
        let start = if cfg!(target_os = "macos") { &["Settings"][..] } else { &["File", "Settings"] };
        let names = self.path(id).into_iter().map(|node| node.name.as_ref());
        start.iter().copied().chain(names).collect::<Vec<_>>().join(SETTINGS_GROUP_SEPARATOR)
    }

    /// `CopySettingsPathAction.createSwingActions`, but for the one that copies a link for the browser.
    fn show_path_menu(&mut self, id: &'static str, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let text = ActionTexts::message("messages.ActionsBundle", "action.CopySettingsPath.text.template", &["Settings"], cx);
        let item = MenuItem::new("CopySettingsPath", text.unwrap_or_else(|| "Copy Settings Path".into()));
        let copy = move |this: &mut Self, _: SharedString, _: &mut Window, cx: &mut Context<Self>| {
            jolt_ui::clipboard::write(this.settings_path(id), cx);
        };
        ContextMenu::show(self, |this| &mut this.menu, vec![MenuEntry::Item(item)], position, copy, window, cx);
    }

    /// The nodes from the top level down to `id`, for the banner's breadcrumbs.
    pub(crate) fn path(&self, id: &str) -> Vec<&SettingsNode> {
        fn walk<'a>(node: &'a SettingsNode, id: &str, path: &mut Vec<&'a SettingsNode>) -> bool {
            path.push(node);
            if node.id == id || node.children.iter().any(|child| walk(child, id, path)) {
                return true;
            }
            path.pop();
            false
        }
        let mut path = Vec::new();
        for node in &self.tree {
            if walk(node, id, &mut path) {
                break;
            }
        }
        path
    }

    pub(crate) fn apply_filter(&self, filter: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !filter.is_empty() {
            self.search.update(cx, |field, cx| field.set_text(filter, cx));
            jolt_ui::text_field::TextField::focus(&self.search, window, cx);
        }
    }

    pub(crate) fn select(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if self.selected == id {
            return;
        }
        // Each page has its own scroll pane, which starts at the top.
        self.page_scroll.set_offset(point(px(0.), px(0.)));
        self.spotlight_scrolls.set(true);
        // The ancestors open so the selected row shows.
        let ancestors: Vec<&'static str> = self.path(id).iter().map(|node| node.id).collect();
        self.selected = id;
        self.tree_view.update(cx, |tree, cx| {
            for ancestor in &ancestors[..ancestors.len().saturating_sub(1)] {
                tree.set_expanded(ancestor, true, cx);
            }
            tree.select(Some(id), cx);
        });
        cx.set_global(LastPage(id));
        self.ensure_page(id, cx);
        self.search_page(cx);
        self.history.truncate(self.history_index + 1);
        self.history.push(id);
        self.history_index = self.history.len() - 1;
        cx.notify();
    }

    /// Builds the page for `id` the first time it is shown; its changes update the dialog (the
    /// Apply button).
    fn ensure_page(&mut self, id: &'static str, cx: &mut Context<Self>) {
        use crate::pages::color_scheme;
        if self.pages.contains_key(id) {
            return;
        }
        // The page of all the color pages is there with any of them, and knows of every scheme's changes
        // (`ColorAndFontOptions`, whose children they are).
        if color_scheme::PAGES.iter().any(|page| page.id == id) {
            self.ensure_page(color_scheme::ID, cx);
        }
        if let Some(page) = crate::pages::create_page(id, cx) {
            page.observe(cx);
            self.pages.insert(id, page);
        }
    }

    /// The page with `id`, which is one of the type `P`, if it was shown.
    pub(crate) fn page<P: 'static>(&self, id: &str) -> Option<gpui::Entity<P>> {
        self.pages.get(id)?.view().downcast().ok()
    }

    /// `selectDefaultExclusion`: the line highlighted on the Default Exclusions page.
    pub(crate) fn select_default_exclusion(&mut self, line: &str, cx: &mut Context<Self>) {
        self.select(crate::pages::DEFAULT_EXCLUSIONS, cx);
        if let Some(page) = self.page::<crate::pages::DefaultExclusionsPage>(crate::pages::DEFAULT_EXCLUSIONS) {
            page.update(cx, |page, cx| page.highlight(line, cx));
        }
    }

    fn is_modified(&self, cx: &App) -> bool {
        self.pages.values().any(|page| page.is_modified(cx))
    }

    /// Applies every modified page (`SettingsEditor.apply`), and shows the first that can't be. Returns whether all were.
    fn apply(&mut self, cx: &mut Context<Self>) -> bool {
        self.error = None;
        let mut failed = None;
        for (id, page) in &self.pages {
            if page.is_modified(cx)
                && let Err(message) = page.apply(cx)
            {
                failed = Some((*id, message));
            }
        }
        crate::storage::save(cx);
        if let Some((id, message)) = failed {
            if self.selected != id {
                self.select(id, cx);
            }
            self.error = Some((id, message));
        }
        cx.notify();
        self.error.is_none()
    }

    /// A change takes away the error that the last try to apply gave.
    pub(crate) fn page_changed(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        cx.notify();
    }

    /// Goes to an action on the Keymap page.
    pub(crate) fn select_action(&mut self, action: &str, cx: &mut Context<Self>) {
        const KEYMAP: &str = "preferences.keymap";
        self.select(KEYMAP, cx);
        if let Some(page) = self.page::<crate::pages::keymap::KeymapPage>(KEYMAP) {
            page.update(cx, |page, cx| page.select_action_when_shown(action, cx));
        }
    }

    fn render_error(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let (_, message) = self.error.as_ref().filter(|(id, _)| *id == self.selected)?;
        Some(error_panel(message.clone(), cx))
    }

    pub(crate) fn toggle(&mut self, id: &'static str, cx: &mut Context<Self>) {
        self.tree_view.update(cx, |tree, cx| tree.toggle(&id, cx));
    }

    fn can_go(&self, back: bool) -> bool {
        if back { self.history_index > 0 } else { self.history_index + 1 < self.history.len() }
    }

    pub(crate) fn go(&mut self, back: bool, cx: &mut Context<Self>) {
        if self.can_go(back) {
            self.history_index = if back { self.history_index - 1 } else { self.history_index + 1 };
            self.selected = self.history[self.history_index];
            self.ensure_page(self.selected, cx);
            let selected = self.selected;
            self.tree_view.update(cx, |tree, cx| tree.select(Some(selected), cx));
            cx.notify();
        }
    }

    /// `SettingsEditor.cancel`: Escape first clears the filter; then the window closes.
    fn cancel(&mut self, _: &Cancel, window: &mut Window, cx: &mut Context<Self>) {
        if !self.search.read(cx).text().is_empty() {
            self.search.update(cx, |field, cx| field.set_text("", cx));
            return;
        }
        self.close(window, cx);
    }

    /// `NonModalWindowWrapper.saveWindowState`, then closes the window.
    pub(crate) fn close(&self, window: &mut Window, cx: &App) {
        if let Some(place) = &self.place {
            (place.keep)(window.bounds(), window, cx);
        }
        window.remove_window();
    }

    /// Back and Forward by the mouse's side buttons, if the keymap has them.
    fn side_button_pressed(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let actions = jolt_ui::popup_menu::ActionClicks::actions(event.modifiers, event.button, event.click_count as u8, cx);
        if let Some(id) = actions.into_iter().next() {
            window.dispatch_action(Box::new(PerformAction { id: id.into() }), cx);
        }
    }

    /// OK: applies the changes and closes.
    fn confirm(&mut self, _: &ConfirmDialog, window: &mut Window, cx: &mut Context<Self>) {
        if self.apply(cx) {
            self.close(window, cx);
        }
    }

    /// `ACTION_FIND` (⌘F): focuses the search field with its text selected.
    fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |field, cx| field.select_all(cx));
        TextField::focus(&self.search, window, cx);
    }

    fn move_selection(&mut self, down: bool, cx: &mut Context<Self>) {
        self.tree_view.update(cx, |tree, cx| tree.move_selection(down, cx));
    }

    /// The text field's actions the dialog takes: Escape, and Up and Down to move in the tree.
    fn perform(&mut self, action: &PerformAction, window: &mut Window, cx: &mut Context<Self>) {
        // The tree's keys are the search field's (`SettingsSearch.delegateKeyEvent`); a page's
        // field keeps its own.
        let searching = self.search.read(cx).is_focused(window);
        match action.id.as_ref() {
            "Find" => self.find(window, cx),
            "EditorEscape" => self.cancel(&Cancel, window, cx),
            "EditorEnter" | "EditorUp" | "EditorDown" if !searching => cx.propagate(),
            "EditorEnter" => self.focus_tree(window, cx),
            "EditorUp" => self.move_selection(false, cx),
            "EditorDown" => self.move_selection(true, cx),
            // The dialog's own `History`.
            "Back" => self.go(true, cx),
            "Forward" => self.go(false, cx),
            // The tree's `TransferHandler.importData`.
            "$Paste" if self.tree_view.read(cx).is_focused(window) => {
                if let Some(text) = jolt_ui::clipboard::read(cx) {
                    self.search.update(cx, |search, cx| search.set_text(&text, cx));
                }
            }
            _ => cx.propagate(),
        }
    }
}

/// The page a settings path names (`findGroupsByPath`): its parts, split at " | " and without a
/// leading "Jolt", "Settings", "Preferences" or "File | Settings", name nodes from the top level
/// down, ignoring case; the last node matched is the hit.
/// A description and links to pages, `width` wide (`createConfigurablesListPanel`).
pub(crate) fn links_panel(
    description: Option<SharedString>,
    pages: &[(&'static str, SharedString)],
    width: f32,
    open: impl Fn(&'static str, &mut App) + Clone + 'static,
    cx: &App,
) -> gpui::Div {
    let theme = cx.theme();
    let text = theme.color_or("Label.foreground", 0xD1D3D9);
    // Lines are the font's height apart, as Swing's labels set them.
    let line_height = px(FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx).height as f32);
    let description = description
        .map(|description| div().w(px(width)).pb(px(DESCRIPTION_GAP)).line_height(line_height).text_color(text).child(description));
    let links = pages.iter().map(|(id, name)| {
        let (id, open) = (*id, open.clone());
        let link = LinkLabel::new(SharedString::from(format!("link-{id}")), name.clone()).action();
        div().px(px(ACTION_FOCUS_INSET)).mb(px(LINK_GAP)).child(link.on_click(move |_, _, cx| open(id, cx)))
    });
    let links = div().pl(px(LINK_INDENT)).flex().flex_col().items_start().children(links);
    div().flex().flex_col().children(description).child(links)
}

fn find_by_path(tree: &[SettingsNode], filter: &str) -> Option<&'static str> {
    path_hit(tree, filter).map(|(id, _)| id)
}

/// The page a settings path names, and the rest of the path after it, which the spotlight looks
/// for (`ConfigurableHit.spotlightFilter`).
fn path_hit(tree: &[SettingsNode], filter: &str) -> Option<(&'static str, String)> {
    if !filter.contains(SETTINGS_GROUP_SEPARATOR) {
        return None;
    }
    let mut parts: Vec<&str> = filter.split(SETTINGS_GROUP_SEPARATOR).map(str::trim).collect();
    for prefix in ["Jolt", "File | Settings", "Preferences", "Settings"] {
        let prefix: Vec<&str> = prefix.split(SETTINGS_GROUP_SEPARATOR).map(str::trim).collect();
        if parts.len() >= prefix.len() && parts.iter().zip(&prefix).all(|(part, word)| part.eq_ignore_ascii_case(word)) {
            parts.drain(..prefix.len());
        }
    }
    let mut current = tree;
    let mut matched = None;
    let mut used = 0;
    for part in &parts {
        let Some(node) = current.iter().find(|node| node.name.eq_ignore_ascii_case(part)) else { break };
        matched = Some(node.id);
        used += 1;
        if node.children.is_empty() {
            break;
        }
        current = &node.children;
    }
    matched.map(|id| (id, parts[used..].join(" ")))
}

/// What a filter finds: the pages whose names contain it, and the pages its words find in their
/// options.
struct Hits<'a> {
    filter: &'a str,
    content: &'a HashSet<&'static str>,
    /// The page a settings path such as "Editor | Font" names, which is then the only hit.
    path: Option<&'static str>,
}

impl Hits<'_> {
    fn name_hit(&self, node: &SettingsNode) -> bool {
        match self.path {
            Some(id) => node.id == id,
            None => node.name.to_lowercase().contains(self.filter),
        }
    }

    /// Whether a node below this one is a hit, so this one shows as its ancestor.
    fn below(&self, node: &SettingsNode) -> bool {
        node.children.iter().any(|child| self.name_hit(child) || self.content.contains(child.id) || self.below(child))
    }
}

/// The name of the group that the tree's top rows are in, once it is scrolled (`GradientViewport.getHeader`), with its height;
/// none where another group starts right below it.
fn group_header(dialog: &WeakEntity<SettingsDialog>, tree: &Tree<&'static str>, cx: &App) -> Option<(f32, AnyElement)> {
    if !tree.is_scrolled_down() {
        return None;
    }
    let theme = cx.theme();
    let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::SEMIBOLD, cx);
    // A label with an icon as large as the expand control's and its border (`JBUI.Borders.empty(2, 10 + getLeftMargin(0), 0, 0)`).
    let label = metrics.height.max(16);
    let height = 2 + label;
    let group = tree.top_node_at((height + 3) as f32).filter(|group| tree.top_node_at(0.) == Some(*group))?;
    let name = dialog.upgrade()?.read(cx).node(group)?.name.clone();
    let x = RENDERER_INSET + MARGIN + 16. + ICON_GAP + 1.;
    let text = theme.color_or("Tree.foreground", 0xD1D3D9);
    Some((height as f32, text_at(x, metrics.label_baseline(2, label), name, FontWeight::SEMIBOLD, text, &metrics, cx).into_any_element()))
}

/// A row of the tree (`SettingsTreeView.MyRenderer`), which spans the row: the expand control
/// and the name after the margin and the depth's indent, the top level in bold, and the project
/// level's icon at the right end.
fn render_row(
    dialog: &WeakEntity<SettingsDialog>,
    row: &TreeRow<&'static str>,
    state: CellState,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(dialog) = dialog.upgrade() else { return div().into_any_element() };
    let this = dialog.read(cx);
    let Some(node) = this.node(row.id) else { return div().into_any_element() };
    let project_level = node.project_level;
    let theme = cx.theme();
    let text = theme.color_or("Tree.foreground", 0xD1D3D9);
    let family = theme.ui_font_family.clone();
    let (weight, metrics) = if state.depth == 1 {
        (FontWeight::SEMIBOLD, FontMetrics::new(&family, theme.ui_font_size, FontWeight::SEMIBOLD, cx))
    } else {
        (FontWeight::NORMAL, FontMetrics::new(&family, theme.ui_font_size, FontWeight::NORMAL, cx))
    };
    let baseline = 2 + metrics.colored_component_baseline(LABEL_HEIGHT);
    let x = MARGIN + INDENT * (state.depth - 1) as f32;
    let id = row.id;
    let toggle = dialog.downgrade();
    let mut item = div().relative().size_full();
    if !row.leaf {
        let chevron = if row.expanded { "expui/general/chevronDown.svg" } else { "expui/general/chevronRight.svg" };
        item = item.child(
            div()
                .absolute()
                .left(px(x + RENDERER_INSET))
                .top(px(2. + ((LABEL_HEIGHT - 16) / 2) as f32))
                .size(px(16.))
                .child(icon(chevron))
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    cx.stop_propagation();
                    toggle.update(cx, |this, cx| this.toggle(id, cx)).ok();
                }),
        );
    }
    if project_level {
        // `AllIcons.General.ProjectConfigurable`, 10 pixels from the right edge.
        let key = "configurable.current.project.tooltip";
        let text = jolt_ui::popup_menu::ActionTexts::message("messages.ProjectConceptBundle", key, &[], cx).unwrap_or_default();
        let badge = jolt_ui::help_tooltip::tipped("project-level", text, icon("expui/general/projectConfigurable.svg").size(px(9.)));
        item =
            item.child(div().absolute().right(px(RENDERER_INSET)).top(px(2. + ((LABEL_HEIGHT - 9) / 2) as f32)).size(px(9.)).child(badge));
    }
    let label = text_at(x + RENDERER_INSET + 16. + ICON_GAP + 1., baseline, node.name.clone(), weight, text, &metrics, cx);
    // A page Jolt hasn't ported shows empty.
    let label = if !node.is_group && !crate::pages::is_ported(node.id) { jolt_ui::unported::Unported::unported(label) } else { label };
    item.child(label).into_any_element()
}

/// Text placed by its baseline, in the UI font.
fn text_at(
    x: f32,
    baseline: i32,
    text: impl Into<SharedString>,
    weight: FontWeight,
    color: gpui::Hsla,
    metrics: &FontMetrics,
    cx: &App,
) -> gpui::Div {
    let theme = cx.theme();
    div()
        .absolute()
        .left(px(x))
        .top(metrics.top_for_baseline(baseline))
        .h(metrics.line_height())
        .line_height(metrics.line_height())
        .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
        .font_weight(weight)
        .text_size(theme.ui_font_size)
        .text_color(color)
        .whitespace_nowrap()
        .child(text.into())
}

/// `RelativeFont.HUGE`, and the error's border at the top and on the other sides (`JBUI.Borders.empty(10, 15, 15, 15)`).
const ERROR_FONT_SCALE: f32 = 1.09 * 1.09;
const ERROR_BORDER: (f32, f32) = (10., 15.);

/// `ConfigurationException.DEFAULT_TITLE`.
fn error_title(cx: &mut App) -> SharedString {
    crate::text::message("messages.OptionsBundle", "cannot.save.settings.default.dialog.title", cx)
}

/// `ConfigurableEditor.setError`: why a page couldn't be applied, below it.
fn error_panel(message: SharedString, cx: &mut App) -> gpui::Div {
    let title = error_title(cx);
    let theme = cx.theme();
    let size = theme.ui_font_size * ERROR_FONT_SCALE;
    let line = FontMetrics::new(&theme.ui_font_family, size, FontWeight::NORMAL, cx).glyph_height();
    let (top, side) = ERROR_BORDER;
    // `LightColors.RED`, and a label's foreground.
    let background = theme.color_or("SearchField.errorBackground", if theme.is_dark() { 0x743A3A } else { 0xFFCCCC });
    let text = div().text_size(size).line_height(line).text_color(theme.color_or("Label.foreground", 0xD1D3D9));
    let title = div().font_weight(FontWeight::SEMIBOLD).child(format!("{title}:"));
    text.flex_none().w_full().bg(background).pt(px(top)).px(px(side)).pb(px(side)).child(title).child(message)
}

/// Tells why a page in a dialog of its own can't be applied (`ConfigurableEditor.setError` without the panel).
pub(crate) fn show_error(message: SharedString, window: &mut Window, cx: &mut App) {
    use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
    let options = AlertOptions {
        title: error_title(cx),
        message,
        options: vec!["OK".into()],
        default: 0,
        icon: AlertIcon::Error,
        do_not_ask: None,
        help: None,
    };
    AlertDialog::show(options, window, |_, _| {}, cx);
}

/// A page's border (`ConfigurableCardPanel`), for a page in a dialog of its own.
pub(crate) fn page_border() -> gpui::Div {
    div().pt(px(PAGE_TOP)).px(px(PAGE_SIDE)).pb(px(PAGE_SIDE))
}

/// A page's size with that border.
pub(crate) fn page_size(page: gpui::Size<f32>) -> gpui::Size<f32> {
    page + gpui::size(2. * PAGE_SIDE, PAGE_TOP + PAGE_SIDE)
}

impl Render for SettingsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let background = theme.color_or("Panel.background", 0x191A1C);
        let border = theme.color_or("Borders.color", 0x26282C);
        let family = theme.ui_font_family.clone();
        let font = jolt_ui::fonts::ui_font(&family);
        let ui_size = theme.ui_font_size;
        let width = f32::from(window.viewport_size().width);

        // The spotlight lights the page's options that answer the filter while the tree or the
        // search field has the focus (`SettingsEditor.installSpotlightRemover`).
        let filter = &self.spotlight_filter;
        let searching = self.tree_view.read(cx).is_focused(window) || self.search.read(cx).is_focused(window);
        let spotlight_filter = if searching && !filter.is_empty() {
            path_hit(&self.tree, filter).map_or(filter.clone(), |(_, rest)| rest)
        } else {
            String::new()
        };
        let spotlight = Spotlight { filter: spotlight_filter, holes: Default::default() };
        cx.set_global(spotlight.clone());

        // The left panel: the splitter's proportion, or the tree's minimum when that is wider
        // (`HONOR_THE_FIRST_MIN_SIZE`).
        let rows = self.rows(cx);
        let bold = jolt_ui::fonts::ui_font(&family);
        for row in &rows {
            let weight = if row.depth == 1 { FontWeight::SEMIBOLD } else { FontWeight::NORMAL };
            let font = gpui::Font { weight, ..bold.clone() };
            // `SimpleColoredComponent.computeTextWidth`: the fragment's `TextLayout` width.
            let text = jolt_ui::text_metrics::java_text_width(&row.name, &font, ui_size, window);
            let bar_shown = {
                let range = self.tree_view.read(cx).scroll_range(cx).get();
                range.content > range.viewport
            };
            let project = if row.project_level { ICON_GAP + 9. } else { 0. };
            let row_width =
                MARGIN + INDENT * (row.depth - 1) as f32 + RENDERER_INSET + 16. + ICON_GAP + 1. + text + 1. + project + RENDERER_INSET;
            // A shown scroll bar's width counts too.
            let bar = if bar_shown { f32::from(scrollbar::THICKNESS) } else { 0. };
            self.tree_min_width = self.tree_min_width.max((row_width + bar).min(MAX_ROW_WIDTH).ceil());
        }
        let page_min_width = self.pages.get(self.selected).map_or(0., |page| page.minimum_width(window, cx));
        let page_min_width = page_min_width.max(BANNER_MIN_WIDTH).min((width - 1. - self.tree_min_width).max(0.));
        let (left_width, _) = jolt_ui::splitter::layout(width, self.proportion, self.tree_min_width, page_min_width);

        let left = self.render_left(rows, left_width, window, cx).into_any_element();
        let (dragged, moved) = (cx.weak_entity(), cx.weak_entity());
        let title_bar = self.render_title_bar(window, cx);
        let least = gpui::size(WIDTH, HEIGHT);
        let resize = jolt_ui::window_header::resize_handler(least, window, cx);
        div()
            .id("settings")
            .key_context("SettingsDialog")
            .on_modifiers_changed(|_, window, cx| {
                _ = jolt_ui::menu_bar::alt_alone(cx);
                jolt_ui::mnemonic::keys_changed(window, cx);
            })
            .track_focus(&self.focus_handle)
            .on_any_mouse_down(jolt_ui::dialog::keep_focus(&self.focus_handle))
            .on_mouse_down(MouseButton::Navigate(NavigationDirection::Back), cx.listener(Self::side_button_pressed))
            .on_mouse_down(MouseButton::Navigate(NavigationDirection::Forward), cx.listener(Self::side_button_pressed))
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::confirm))
            .on_action(|_: &FocusNextComponent, window, cx| window.focus_next(cx))
            .on_action(|_: &FocusPreviousComponent, window, cx| window.focus_prev(cx))
            .on_action(cx.listener(Self::perform))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                HelpTopics::key(Some(&help_topic(this.selected)), event, cx);
                if jolt_ui::dialog::closes_window(&event.keystroke, cx) {
                    cx.stop_propagation();
                    this.cancel(&Cancel, window, cx);
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(background)
            .font(font)
            .text_size(ui_size)
            .child(title_bar)
            .children(self.menu.render(window))
            .child(
                div().flex_1().min_h_0().child(
                    Splitter::new(
                        "settings-splitter",
                        false,
                        self.proportion,
                        left,
                        div()
                            .size_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(self.render_banner(window, cx))
                            .child({
                                // The page is as wide as the viewport, or as its panel prefers when
                                // that is wider, and then scrolls sideways (`JBScrollPane`); an
                                // opaque bar takes its room from the viewport while it shows.
                                let bar_room = if self.page_scrollbar.read(cx).takes_space(cx) { scrollbar::THICKNESS } else { px(0.) };
                                let viewport = width - left_width - 1. - f32::from(bar_room);
                                let preferred = self.pages.get(self.selected).map_or(0., |page| match page.margin() {
                                    crate::pages::Margin::Dsl => page.preferred_width(cx) + 2. * PAGE_SIDE,
                                    crate::pages::Margin::None | crate::pages::Margin::Panel => 0.,
                                });
                                let page_width = viewport.max(preferred);
                                let page = div().w(px(page_width)).child(self.render_page(page_width, cx));
                                if self.pages.get(self.selected).is_some_and(|page| page.scrolls_itself()) {
                                    // `Configurable.NoScroll`: the page supplies its own scrolling list.
                                    div().flex_1().min_h_0().child(page.h_full()).into_any_element()
                                } else {
                                    scrollbar::scroll_pane_under(
                                        "settings-page",
                                        page,
                                        Some(GradientEdges::top(FADING, background).over(&self.page_scroll).into_any_element()),
                                        &self.page_scroll,
                                        &self.page_scrollbar,
                                        &self.page_horizontal_scrollbar,
                                        cx,
                                    )
                                    .flex_1()
                                    .min_h_0()
                                    .child(self.render_spotlight(spotlight.holes.clone(), background, cx))
                                    .into_any_element()
                                }
                            })
                            .children(self.render_error(cx)),
                    )
                    .minimum_sizes(self.tree_min_width, page_min_width)
                    .on_dragged(move |proportion, cx| {
                        _ = dragged.update(cx, |this, cx| {
                            this.proportion = proportion;
                            cx.notify();
                        })
                    })
                    .on_moved(move |proportion, cx| {
                        _ = moved.update(cx, |this, cx| {
                            this.proportion = proportion;
                            cx.notify();
                        });
                        AppProperties::set(PROPORTION_KEY, serde_json::json!(proportion));
                    }),
                ),
            )
            .child(div().h(px(1.)).w_full().flex_none().bg(border))
            .child(self.render_buttons(cx))
            .map(|dialog| jolt_ui::window_header::bordered(dialog, window, cx))
            .children(resize)
    }
}

impl SettingsDialog {
    /// The title bar (`jolt_ui::dialog::title_bar`): "Settings \u{2013} project".
    fn render_title_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let title = cx.try_global::<crate::DialogTitle>().map_or(SharedString::from(TITLE), |title| title.0.clone());
        jolt_ui::dialog::title_bar(title, window, cx)
    }

    fn render_left(&self, rows: Vec<Row>, left_width: f32, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let no_hits = rows.is_empty();
        let has_filter = !self.search.read(cx).text().is_empty();
        let search = self.search.clone();
        let field_background = if no_hits {
            theme.color_or("SearchField.errorBackground", 0x56272B)
        } else {
            theme.color_or("TextField.background", 0x191A1C)
        };

        let bar_shown = {
            let range = self.tree_view.read(cx).scroll_range(cx).get();
            range.content > range.viewport
        };
        div()
            .w(px(left_width))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .child(
                // The search field (`SettingsSearch`: a `SearchTextField` with history, its border
                // a `DarculaTextBorder`): the magnifier before the text and, with text, the clear
                // button after it.
                div().h(px(search_strip(cx))).flex_none().pt(px(SEARCH_PANEL_TOP)).px(px(SEARCH_PANEL_SIDE)).child(
                    BorderedField::new(self.search.clone(), left_width - 2. * SEARCH_PANEL_SIDE)
                        .background(field_background)
                        // `SettingsSearch.updateToolTipText`.
                        .tooltip(jolt_ui::popup_menu::ActionShortcuts::text("Find", cx).map(HelpTooltip::new))
                        .history(&self.search_history, cx)
                        .with_extension(Extension::clear(has_filter, move |_, cx| {
                            search.update(cx, |field, cx| field.set_text("", cx));
                        })),
                ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(self.tree_view.clone())
                    // The rows' minimum width counts the bar once it shows, so render again
                    // when it starts or stops showing.
                    .child({
                        let range = self.tree_view.read(cx).scroll_range(cx);
                        let shown = bar_shown;
                        let dialog = cx.weak_entity();
                        canvas(
                            |_, _, _| {},
                            move |_, _, window, _| {
                                let range = range.get();
                                if (range.content > range.viewport) != shown {
                                    let dialog = dialog.clone();
                                    window.on_next_frame(move |_, cx| {
                                        dialog.update(cx, |_, cx| cx.notify()).ok();
                                    });
                                }
                            },
                        )
                        .absolute()
                        .size_full()
                    }),
            )
    }

    /// The spotlight's overlay over the page (`GlassPanel.paintSpotlight`). The first time it
    /// lights an option on a page, the page scrolls to center it (`SpotlightPainter.center`).
    fn render_spotlight(&self, holes: Rc<RefCell<Vec<Bounds<Pixels>>>>, background: gpui::Hsla, cx: &App) -> impl IntoElement {
        let (overlay, border) = crate::spotlight::colors(background, cx);
        let scroll = self.page_scroll.clone();
        let allow_scroll = self.spotlight_scrolls.clone();
        canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                let holes = holes.borrow();
                if let Some(first) = holes.first()
                    && allow_scroll.get()
                {
                    allow_scroll.set(false);
                    let offset = scroll.offset();
                    let center = first.center().y - bounds.top() - offset.y;
                    let target = (center - bounds.size.height / 2.).clamp(px(0.), scroll.max_offset().y.max(px(0.)));
                    if target != -offset.y {
                        scroll.set_offset(point(offset.x, -target));
                        jolt_ui::refresh_after_draw(window, cx);
                        return;
                    }
                }
                crate::spotlight::paint(bounds, &holes, overlay, border, window);
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// `ConfigurableEditorBanner`: bold breadcrumbs of the selected page, and the history and pin
    /// buttons.
    fn render_banner(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tooltip = crate::text::message("messages.ProjectConceptBundle", "configurable.current.project.tooltip", cx);
        let theme = cx.theme();
        let family = theme.ui_font_family.clone();
        let size = theme.ui_font_size;
        let mut banner = div().relative().h(px(BANNER_HEIGHT)).flex_none().w_full();
        // `SimpleBanner.centerComponentsVertically` (`ide.settings.header.centered`), beside the breadcrumbs' 23 pixels.
        let centered = |height: f32| ((23. - height) / 2.).trunc();
        let path = self.path(self.selected);
        let project_level = path.last().is_some_and(|node| node.project_level);
        let crumbs = path.into_iter().map(|node| Crumb::new(node.name.clone())).collect();
        let (this, page) = (cx.weak_entity(), self.selected);
        let crumbs = Breadcrumbs::new("page-path", crumbs)
            .bold()
            .on_context_menu(move |_, at, window, cx| this.update(cx, |this, cx| this.show_path_menu(page, at, window, cx)).is_ok());
        const CRUMBS_LEFT: f32 = 6.;
        let mut x = CRUMBS_LEFT + crumbs.width(window, cx);
        banner = banner.child(div().absolute().left(px(CRUMBS_LEFT)).top(px(5.)).child(crumbs));
        if project_level {
            // `myProjectIcon`, in an empty border (0, 4, 0, 8).
            const ICON: f32 = 9.;
            let label = div()
                .id("project-level")
                .absolute()
                .left(px(x))
                .top(px(5. + centered(ICON)))
                .w(px(4. + ICON + 8.))
                .h(px(ICON))
                .pl(px(4.))
                .child(icon("expui/general/projectConfigurable.svg").size(px(ICON)));
            // `setToolTipText`, which the New UI shows as a help tooltip.
            banner = banner.child(jolt_ui::help_tooltip::HelpTooltip::new(tooltip).wrap(label, "project-level"));
            x += 4. + ICON + 8.;
        }
        // "Revert changes" (an `ActionLink`), while the page is modified.
        if let Some(page) = self.pages.get(self.selected)
            && page.is_modified(cx)
        {
            let link = theme.color_or("Link.activeForeground", 0x71A1FE);
            let regular = FontMetrics::new(&family, size, FontWeight::NORMAL, cx);
            let id = self.selected;
            banner = banner.child(
                text_at(
                    x + 1.,
                    5 + centered(regular.height as f32) as i32 + regular.ascent,
                    "Revert changes",
                    FontWeight::NORMAL,
                    link,
                    &regular,
                    cx,
                )
                .id("revert")
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(page) = this.pages.get(id) {
                        page.reset(cx);
                        this.error = None;
                    }
                })),
            );
        }
        // `withHistoryToolbar`, whose last button only the non-modal dialog has (`createModeAction`).
        let button = |id: &'static str, icon: &'static str, action: &'static str, back: bool| {
            ActionButton::new(id, icon).action(action, None).disabled(!self.can_go(back)).on_click(cx.listener(move |this, _, _, cx| {
                this.go(back, cx);
            }))
        };
        let toolbar = ActionToolbar::new("history").button(button("back", "expui/general/left.svg", "Back", true)).button(button(
            "forward",
            "expui/general/right.svg",
            "Forward",
            false,
        ));
        let toolbar = if self.is_modal {
            toolbar
        } else {
            let pressed = jolt_ui::current_theme::action_button::pressed_background(theme);
            let text = crate::text::optional_message("messages.IdeBundle", "action.ToggleAction.text.pin.window", cx).unwrap_or_default();
            toolbar.button(
                ActionButton::new("pin", "expui/general/pin.svg")
                    .tooltip(text)
                    .pushed(crate::floats(), pressed, gpui::transparent_black())
                    .on_click(cx.listener(|_, _, window, cx| {
                        crate::set_floats(!crate::floats(), window, cx);
                        cx.notify();
                    })),
            )
        };
        let width = toolbar.preferred_width(theme);
        let toolbar = div().absolute().right_0().top_0().w(px(width)).h(px(BANNER_HEIGHT)).flex().items_center().child(toolbar);
        banner.child(toolbar.debug_selector(|| "history".into()))
    }

    /// The selected page: a group's description and links to its children
    /// (`ConfigurablesListPanel`); pages not ported yet are empty.
    fn render_page(&self, width: f32, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(page) = self.pages.get(self.selected) {
            page.set_width(width - 2. * PAGE_SIDE, cx);
            let view = page.view();
            return match page.margin() {
                crate::pages::Margin::None => div().size_full().child(view),
                crate::pages::Margin::Panel => page_border().size_full().child(view),
                crate::pages::Margin::Dsl => {
                    let panel = div().pt(px(5.)).px(px(PAGE_SIDE)).pb(px(10.)).child(view);
                    if page.scrolls_itself() { panel.size_full() } else { panel }
                }
            };
        }
        let page = div().pt(px(PAGE_TOP)).px(px(PAGE_SIDE)).pb(px(16.));
        let Some(node) = self.node(self.selected).filter(|node| node.is_group) else { return page };
        let children: Vec<(&'static str, SharedString)> = node.children.iter().map(|child| (child.id, child.name.clone().into())).collect();
        let description = node.description.clone().map(SharedString::from);
        let this = cx.weak_entity();
        let open = move |id: &'static str, cx: &mut App| _ = this.update(cx, |this, cx| this.select(id, cx));
        page.child(links_panel(description, &children, width - 2. * PAGE_SIDE, open, cx))
    }

    /// The help button at the left; Cancel, Apply and OK at the right, 6 pixels apart, or OK, Cancel and Apply on Windows and Linux.
    fn render_buttons(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let cancel = Button::new("cancel", "Cancel").on_click(cx.listener(|this, _, window, cx| this.close(window, cx)));
        let apply = Button::new("apply", "\u{1B}Apply").enabled(self.is_modified(cx));
        let apply = apply.on_click(cx.listener(|this, _, _, cx| _ = this.apply(cx)));
        let ok = Button::new("ok", "OK").default_button(true);
        let ok = ok.on_click(cx.listener(|this, _, window, cx| this.confirm(&ConfirmDialog, window, cx)));
        let buttons = if jolt_ui::dialog::is_mac_like(cx) { [cancel, apply, ok] } else { [ok, cancel, apply] };
        // `SettingsEditor.setHelpTooltip`, which stays as it is a help button's.
        let help = HelpTooltip::new("").description(HelpTopics::description(cx)).never_hide_on_timeout();
        div()
            .h(px(jolt_ui::button::height(cx) + 2. * BUTTON_PANEL_Y))
            .w_full()
            .flex_none()
            .flex()
            .pt(px(8.))
            .px(px(12.))
            .child(div().pt(px(3.)).child(HelpTopics::button_with("help", help_topic(self.selected), help, cx)))
            .child(div().flex_1())
            .child(div().flex().gap(px(6.)).children(buttons))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn the_last_of_two_pages_selected_at_once_stays(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let (dialog, mut cx) = cx.add_window_view(|window, cx| SettingsDialog::new(None, false, window, cx));
        dialog.update_in(&mut cx, |dialog, _, cx| {
            dialog.select("preferences.keymap", cx);
            dialog.select("preferences.lookFeel", cx);
        });
        dialog.read_with(&cx, |dialog, cx| {
            assert_eq!(dialog.selected, "preferences.lookFeel");
            assert_eq!(dialog.tree_view.read(cx).selected(), Some(&"preferences.lookFeel"));
        });
    }

    #[gpui::test]
    fn a_pages_path_is_copied_and_finds_it(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            bind_keys(cx);
            jolt_ui::clipboard::keep_private(Some(String::new()), cx);
        });
        let (dialog, mut cx) = cx.add_window_view(|window, cx| SettingsDialog::new(None, false, window, cx));
        let cx = &mut cx;
        dialog.update_in(cx, |dialog, window, cx| {
            dialog.select("preferences.keymap", cx);
            dialog.focus_tree(window, cx);
        });
        let start = if cfg!(target_os = "macos") { "Settings" } else { "File | Settings" };
        let copied = |cx: &gpui::VisualTestContext| cx.read(|cx| jolt_ui::clipboard::read(cx)).unwrap_or_default();
        cx.simulate_keystrokes(if cfg!(target_os = "macos") { "cmd-c" } else { "ctrl-c" });
        assert_eq!(copied(cx), format!("{start} | Keymap"));
        let path = dialog.read_with(cx, |dialog, _| dialog.settings_path("preferences.lookFeel"));
        assert_eq!(path, format!("{start} | Appearance & Behavior | Appearance"));

        cx.update(|_, cx| jolt_ui::clipboard::write(path, cx));
        cx.dispatch_action(PerformAction { id: "$Paste".into() });
        dialog.read_with(cx, |dialog, _| assert_eq!(dialog.selected, "preferences.lookFeel"));
    }

    #[gpui::test]
    fn back_and_forward_go_through_the_pages(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            bind_keys(cx);
        });
        let (dialog, mut cx) = cx.add_window_view(|window, cx| SettingsDialog::new(None, false, window, cx));
        let cx = &mut cx;
        dialog.update_in(cx, |dialog, window, cx| {
            dialog.select("preferences.keymap", cx);
            dialog.select("preferences.lookFeel", cx);
            dialog.focus_tree(window, cx);
        });
        for (action, page) in [("Back", "preferences.keymap"), ("Forward", "preferences.lookFeel"), ("Forward", "preferences.lookFeel")] {
            cx.dispatch_action(PerformAction { id: action.into() });
            dialog.read_with(cx, |dialog, _| assert_eq!(dialog.selected, page, "after {action}"));
        }
    }

    #[gpui::test]
    fn the_pin_is_kept(cx: &mut gpui::TestAppContext) {
        let folder = tempfile::tempdir().expect("a folder");
        crate::storage::use_test_folder(folder.path().join("settings"));
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            bind_keys(cx);
        });
        let (_, mut cx) = cx.add_window_view(|window, cx| SettingsDialog::new(None, false, window, cx));
        let cx = &mut cx;
        // Off macOS the window has a header of its own above it.
        let last_button = |cx: &mut gpui::VisualTestContext| {
            let toolbar = cx.debug_bounds("history").expect("the toolbar");
            point(toolbar.right() - toolbar.size.height / 2., toolbar.center().y)
        };
        assert!(crate::floats());
        for floats in [false, true] {
            let pin = last_button(cx);
            cx.simulate_click(pin, gpui::Modifiers::default());
            assert_eq!(crate::floats(), floats);
        }
        // The modal dialog has no pin: Forward is there, with nowhere to go.
        let mut modal = cx.cx.clone();
        let (_, mut cx) = modal.add_window_view(|window, cx| SettingsDialog::new(None, true, window, cx));
        let forward = last_button(&mut cx);
        cx.simulate_click(forward, gpui::Modifiers::default());
        assert!(crate::floats());
    }
}
