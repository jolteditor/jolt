// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/openapi/ui/MasterDetailsComponent.java
// - platform/platform-api/src/com/intellij/ui/AutoScrollToSourceHandler.kt

//! A tree of named items with the page of the selected one beside it (`MasterDetailsComponent`): the actions on the items are in a
//! toolbar over the tree and in the tree's menu. A page is made when its item is first selected, and kept.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyView, App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement, Keystroke,
    MouseButton, ParentElement as _, Pixels, Point, Render, SharedString, Styled as _, Subscription, Task, Window, div,
};

use crate::ActiveTheme as _;
use crate::colored_text::{ColoredCell, Fragment};
use crate::current_theme;
use crate::details_component::DetailsComponent;
use crate::list_popup::{ListEntry, ListItem, ListStyle};
use crate::popup_menu::{ActionTexts, ContextMenu, MenuEntry, MenuIcon, MenuItem};
use crate::splitter::Splitter;
use crate::strings::natural_compare;
use crate::toolbar_decorator::{ExtraAction, ToolbarDecorator, key_text};
use crate::tree::{self, CellState, Tree, TreeEvent, TreeId, TreeLayout, TreeNode, TreeRow};

/// The share of the width that the tree starts with.
const SHARE: f32 = 0.2;
/// The least width of the side with the tree.
const LEAST_TREE_WIDTH: f32 = 100.;
/// `ide.autoscroll.to.source.delay`: how long after another item is selected by a key its page shows.
const PAGE_DELAY: Duration = Duration::from_millis(100);

/// An item, or a group of them (`MyNode`).
#[derive(Clone, Debug)]
pub struct MasterNode<K> {
    pub id: K,
    pub name: SharedString,
    pub is_bold: bool,
    pub icon: Option<SharedString>,
    /// Gray text after the name (`getLocationString`).
    pub location: Option<SharedString>,
    pub children: Vec<MasterNode<K>>,
}

impl<K> MasterNode<K> {
    pub fn new(id: K, name: impl Into<SharedString>) -> Self {
        Self { id, name: name.into(), is_bold: false, icon: None, location: None, children: Vec::new() }
    }

    pub fn icon(mut self, icon: impl Into<SharedString>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    pub fn bold(mut self) -> Self {
        self.is_bold = true;
        self
    }

    pub fn location(mut self, location: impl Into<SharedString>) -> Self {
        self.location = Some(location.into());
        self
    }

    pub fn children(mut self, children: Vec<MasterNode<K>>) -> Self {
        self.children = children;
        self
    }
}

type IsEnabled<K> = Rc<dyn Fn(&[K], &App) -> bool>;
type Run = Rc<dyn Fn(&mut Window, &mut App)>;
type Choose = Rc<dyn Fn(&SharedString, &mut Window, &mut App)>;

/// What an action does.
#[derive(Clone)]
enum Does {
    Run(Run),
    /// A group: a popup under its button has what to choose from, the one with this index selected, and a submenu in the tree's menu.
    Offer(Vec<Choice>, usize, Choose),
}

/// One of the actions of a group.
#[derive(Clone)]
pub struct Choice {
    pub id: SharedString,
    pub text: SharedString,
    pub icon: Option<SharedString>,
}

/// An action on the items.
#[derive(Clone)]
pub struct MasterAction<K> {
    icon: SharedString,
    text: SharedString,
    shortcut: Option<Keystroke>,
    is_enabled: IsEnabled<K>,
    does: Does,
}

impl<K> MasterAction<K> {
    pub fn new(icon: impl Into<SharedString>, text: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self { icon: icon.into(), text: text.into(), shortcut: None, is_enabled: Rc::new(|_, _| true), does: Does::Run(Rc::new(run)) }
    }

    /// One that offers `choices` (`MyActionGroupWrapper`). If there is only one, its button chooses that without asking.
    pub fn group(
        icon: impl Into<SharedString>,
        text: impl Into<SharedString>,
        choices: Vec<Choice>,
        choose: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self { does: Does::Offer(choices, 0, Rc::new(choose)), ..Self::new(icon, text, |_, _| {}) }
    }

    /// Which of a group's choices is selected at first (`ActionGroupWithPreselection.getDefaultIndex`).
    pub fn preselected(mut self, index: usize) -> Self {
        if let Does::Offer(_, preselected, _) = &mut self.does {
            *preselected = index;
        }
        self
    }

    /// The key that runs it from the tree.
    pub fn shortcut(mut self, key: &'static str) -> Self {
        self.shortcut = Keystroke::parse(key).ok();
        self
    }

    /// Whether it can run with these items selected, in the order they were selected.
    pub fn enabled(mut self, is_enabled: impl Fn(&[K], &App) -> bool + 'static) -> Self {
        self.is_enabled = Rc::new(is_enabled);
        self
    }
}

/// The key of a list's Delete button (`CommonActionsPanel.getCommonShortcut`).
pub const DELETE_KEY: &str = if cfg!(target_os = "macos") { "cmd-backspace" } else { "alt-delete" };

pub enum MasterDetailsEvent<K> {
    /// Another item's page shows, or that of none.
    Shown(Option<K>),
    /// An item was removed (`onItemDeleted`).
    Removed(K),
    /// The divider was moved: the share of the width that the tree has now.
    Moved(f32),
}

type MakePage<K> = Rc<dyn Fn(&K, &mut Window, &mut App) -> AnyView>;
/// Makes the page of several items, if they have one together.
type MakePageOfSeveral<K> = Rc<dyn Fn(&[K], &mut Window, &mut App) -> Option<AnyView>>;

pub struct MasterDetails<K: TreeId> {
    nodes: Vec<MasterNode<K>>,
    tree: Entity<Tree<K>>,
    /// What the rows show, for the tree's renderer.
    looks: Rc<std::cell::RefCell<HashMap<K, MasterNode<K>>>>,
    details: Entity<DetailsComponent>,
    make_page: MakePage<K>,
    page_of_several: Option<MakePageOfSeveral<K>>,
    pages: HashMap<K, AnyView>,
    shown: Option<K>,
    /// The page to show soon.
    pending: Option<Task<()>>,
    actions: Vec<MasterAction<K>>,
    share: f32,
    menu: ContextMenu,
    _tree_events: Subscription,
}

impl<K: TreeId> EventEmitter<MasterDetailsEvent<K>> for MasterDetails<K> {}

impl<K: TreeId> Focusable for MasterDetails<K> {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.tree.focus_handle(cx)
    }
}

fn cell<K: TreeId>(node: &MasterNode<K>, state: &CellState, cx: &App) -> ColoredCell {
    let theme = cx.theme();
    let selected = state.selected.then(|| current_theme::tree::forced_selection_foreground(theme)).flatten();
    let color = selected.unwrap_or_else(|| current_theme::tree::foreground(theme));
    let gray = selected.unwrap_or_else(|| current_theme::window::info_foreground(theme));
    let cell = ColoredCell::new(state.row_height);
    let cell = if let Some(icon) = &node.icon { cell.icon(icon.clone()) } else { cell };
    let name = if node.is_bold { Fragment::bold(node.name.clone(), color) } else { Fragment::new(node.name.clone(), color) };
    let cell = cell.append(name);
    match &node.location {
        Some(location) => cell.append(Fragment::new(" ", color)).append(Fragment::new(location.clone(), gray)),
        None => cell,
    }
}

impl<K: TreeId> MasterDetails<K> {
    /// `make_page` makes the page of an item. `nothing` says what to do while none is selected (`getEmptySelectionString`).
    pub fn new(
        nothing: impl Into<SharedString>,
        make_page: impl Fn(&K, &mut Window, &mut App) -> AnyView + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let looks: Rc<std::cell::RefCell<HashMap<K, MasterNode<K>>>> = Rc::default();
        let tree = cx.new(|cx| {
            let layout = TreeLayout::from_theme(cx);
            let drawn = looks.clone();
            let draw = move |row: &TreeRow<K>, state: CellState, _: &mut Window, cx: &mut App| {
                let cell = drawn.borrow().get(&row.id).map(|node| cell(node, &state, cx));
                tree::paint_element(cell.unwrap_or_else(|| ColoredCell::new(state.row_height)))
            };
            let mut tree = Tree::new(layout, draw, cx).root_handles(true);
            let measured = looks.clone();
            tree.set_cell_width(move |row, window, cx| {
                let state = CellState::measuring(row, layout.row_height);
                measured.borrow().get(&row.id).map_or(0., |node| cell(node, &state, cx).preferred_width(window, cx))
            });
            tree.set_multiple_selection(true);
            let empty = ActionTexts::message("messages.UIBundle", "message.nothingToShow", &[], cx);
            tree.set_empty_text(Some(empty.unwrap_or_else(|| "Nothing to show".into())), cx);
            tree
        });
        let events = cx.subscribe_in(&tree, window, Self::tree_event);
        let details = cx.new(|cx| {
            let mut details = DetailsComponent::new(false);
            details.set_empty_text(nothing, cx);
            details
        });
        Self {
            nodes: Vec::new(),
            tree,
            looks,
            details,
            make_page: Rc::new(make_page),
            page_of_several: None,
            pages: HashMap::new(),
            shown: None,
            pending: None,
            actions: Vec::new(),
            share: SHARE,
            menu: ContextMenu::default(),
            _tree_events: events,
        }
    }

    /// Shows a page of their own while several items are selected (`updateMultiSelection`). Without one for them the first one's shows.
    pub fn set_page_of_several(&mut self, make: impl Fn(&[K], &mut Window, &mut App) -> Option<AnyView> + 'static) {
        self.page_of_several = Some(Rc::new(make));
    }

    /// `createActions`.
    pub fn set_actions(&mut self, actions: Vec<MasterAction<K>>, cx: &mut Context<Self>) {
        self.actions = actions;
        cx.notify();
    }

    /// The share of the width that the tree has.
    pub fn set_share(&mut self, share: f32, cx: &mut Context<Self>) {
        self.share = share;
        cx.notify();
    }

    pub fn tree(&self) -> &Entity<Tree<K>> {
        &self.tree
    }

    pub fn details(&self) -> &Entity<DetailsComponent> {
        &self.details
    }

    pub fn nodes(&self) -> &[MasterNode<K>] {
        &self.nodes
    }

    /// The selected items, in the order they were selected (`getSelectionPaths`).
    pub fn selection(&self, cx: &App) -> Vec<K> {
        self.tree.read(cx).selection_order()
    }

    /// The item selected first, whose page shows (`getSelectionPath`).
    pub fn selected(&self, cx: &App) -> Option<K> {
        self.selection(cx).into_iter().next()
    }

    /// The item whose page shows.
    pub fn shown(&self) -> Option<&K> {
        self.shown.as_ref()
    }

    /// Other items, in the order of their names, without the pages of those before (`clearChildren`, `sortDescendants`).
    pub fn set_nodes(&mut self, mut nodes: Vec<MasterNode<K>>, cx: &mut Context<Self>) {
        fn sort<K>(nodes: &mut [MasterNode<K>]) {
            nodes.sort_by(|one, other| natural_compare(&one.name, &other.name));
            nodes.iter_mut().for_each(|node| sort(&mut node.children));
        }
        sort(&mut nodes);
        self.nodes = nodes;
        self.pages.clear();
        self.shown = None;
        self.pending = None;
        self.details.update(cx, |details, cx| details.set_content(None, cx));
        self.reload(cx);
    }

    /// Adds an item to a group, or to none, at the place that its name has among the others (`addNode`).
    pub fn add_node(&mut self, node: MasterNode<K>, parent: Option<&K>, cx: &mut Context<Self>) {
        let siblings = match parent {
            Some(parent) => find_mut(&mut self.nodes, parent).map(|parent| &mut parent.children),
            None => Some(&mut self.nodes),
        };
        let Some(siblings) = siblings else { return };
        // `TreeUtil.indexedBinarySearch`: at an equal one where there is any. Renamed ones may be out of order.
        let (mut low, mut high) = (0, siblings.len());
        while low < high {
            let middle = (low + high - 1) / 2;
            match natural_compare(&siblings[middle].name, &node.name) {
                std::cmp::Ordering::Less => low = middle + 1,
                std::cmp::Ordering::Greater => high = middle,
                std::cmp::Ordering::Equal => {
                    low = middle;
                    break;
                }
            }
        }
        siblings.insert(low, node);
        self.reload(cx);
    }

    /// Changes how an item looks, which stays where it is (`TREE_UPDATER`).
    pub fn update_node(&mut self, id: &K, change: impl FnOnce(&mut MasterNode<K>), cx: &mut Context<Self>) {
        if let Some(node) = find_mut(&mut self.nodes, id) {
            change(node);
            self.reload(cx);
        }
    }

    /// Removes items and selects the one after them, or before (`removeNodes`).
    pub fn remove(&mut self, ids: &[K], window: &mut Window, cx: &mut Context<Self>) {
        let mut next = None;
        for id in ids {
            let Some((parent, index)) = place(&self.nodes, None, id) else { continue };
            let siblings = match &parent {
                Some(parent) => find_mut(&mut self.nodes, parent).map(|parent| &mut parent.children),
                None => Some(&mut self.nodes),
            };
            let Some(siblings) = siblings else { continue };
            let removed = siblings.remove(index);
            next = Some((parent, index));
            fn all<K: Clone>(node: &MasterNode<K>, found: &mut Vec<K>) {
                found.push(node.id.clone());
                node.children.iter().for_each(|child| all(child, found));
            }
            let mut gone = Vec::new();
            all(&removed, &mut gone);
            for id in gone {
                self.pages.remove(&id);
            }
            cx.emit(MasterDetailsEvent::Removed(removed.id));
        }
        let Some((parent, index)) = next else { return };
        let siblings = match &parent {
            Some(parent) => find(&self.nodes, parent).map_or(&[][..], |parent| &parent.children),
            None => &self.nodes[..],
        };
        let next = siblings.get(index).or_else(|| siblings.get(index.checked_sub(1)?)).or(siblings.first());
        let next = next.map(|node| node.id.clone());
        self.reload(cx);
        let is_left = next.is_some();
        self.select(next, window, cx);
        if is_left {
            window.focus(&self.focus_handle(cx), cx);
        }
    }

    /// Selects an item and shows its page.
    pub fn select(&mut self, id: Option<K>, window: &mut Window, cx: &mut Context<Self>) {
        self.tree.update(cx, |tree, cx| match id {
            // `TreeUtil.selectInTree`.
            Some(id) => {
                tree.expand_path(&id, cx);
                tree.select_path_centered(id, cx);
            }
            None => tree.select(None, cx),
        });
        self.show_selected(window, cx);
    }

    /// The names of an item and of the groups it is in, to find it again with [`Self::select_path`] (`getNodePathString`).
    pub fn path(&self, id: &K) -> Option<String> {
        fn names<K: PartialEq>(nodes: &[MasterNode<K>], id: &K) -> Option<Vec<SharedString>> {
            nodes.iter().find_map(|node| {
                let below = if node.id == *id { Vec::new() } else { names(&node.children, id)? };
                Some(std::iter::once(node.name.clone()).chain(below).collect())
            })
        }
        // It goes up to the first without a name.
        let names = names(&self.nodes, id)?;
        let start = names.iter().rposition(|name| name.trim().is_empty()).map_or(0, |blank| blank + 1);
        Some(names[start..].join("|"))
    }

    /// Selects the item at a path, else the first (`restoreLastSelection`).
    pub fn select_path(&mut self, path: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let mut level: Vec<&MasterNode<K>> = self.nodes.iter().collect();
        let mut found = None;
        while found.is_none() && !level.is_empty() {
            found = level.iter().find(|node| path.is_some() && self.path(&node.id).as_deref() == path).map(|node| node.id.clone());
            level = level.into_iter().flat_map(|node| &node.children).collect();
        }
        let first = self.nodes.first().map(|node| node.id.clone());
        self.select(found.or(first), window, cx);
    }

    /// Says what is wrong with the names, and selects the item whose name is empty or already another's. `kind` starts the message
    /// about the latter (`checkForEmptyAndDuplicatedNames`).
    pub fn check_names(&mut self, kind: &str, window: &mut Window, cx: &mut Context<Self>) -> Option<SharedString> {
        /// The first with a wrong name, and whether the name is empty.
        fn wrong<K>(nodes: &[MasterNode<K>]) -> Option<(&MasterNode<K>, bool)> {
            let mut names = std::collections::HashSet::new();
            nodes.iter().find_map(|node| {
                let is_empty = node.name.trim().is_empty();
                if is_empty || !names.insert(&node.name) { Some((node, is_empty)) } else { wrong(&node.children) }
            })
        }
        let (node, is_empty) = wrong(&self.nodes)?;
        let (id, name) = (node.id.clone(), node.name.clone());
        let message = |key: &str, arguments: &[&str]| ActionTexts::message("messages.UIBundle", key, arguments, cx);
        let text = if is_empty {
            message("master.detail.err.empty.name", &[]).unwrap_or_else(|| "Name should contain non-space characters".into())
        } else {
            message("master.detail.err.duplicate", &[kind, &name])
                .unwrap_or_else(|| format!("{kind} with the name '{name}' already exists").into())
        };
        let selected = self.selected(cx).and_then(|id| find(&self.nodes, &id).map(|node| node.name.clone()));
        if is_empty || selected != Some(name) {
            self.select(Some(id), window, cx);
        }
        Some(text)
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        fn rows<K: TreeId>(nodes: &[MasterNode<K>], looks: &mut HashMap<K, MasterNode<K>>) -> Vec<TreeNode<K>> {
            let row = |node: &MasterNode<K>| {
                looks.insert(node.id.clone(), MasterNode { children: Vec::new(), ..node.clone() });
                let children = rows(&node.children, looks);
                if children.is_empty() { TreeNode::leaf(node.id.clone()) } else { TreeNode::branch(node.id.clone(), children) }
            };
            nodes.iter().map(row).collect()
        }
        let mut looks = HashMap::new();
        let roots = rows(&self.nodes, &mut looks);
        self.looks.replace(looks);
        self.tree.update(cx, |tree, cx| tree.set_roots(roots, cx));
        cx.notify();
    }

    fn tree_event(&mut self, _: &Entity<Tree<K>>, event: &TreeEvent<K>, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            TreeEvent::SelectionChanged(_) => {
                self.pending = Some(cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(PAGE_DELAY).await;
                    this.update_in(cx, |this, window, cx| this.show_selected(window, cx)).ok();
                }));
                cx.notify();
            }
            TreeEvent::ContextMenu { position, .. } => self.show_menu(*position, window, cx),
            _ => {}
        }
    }

    /// `updateSelectionFromTree`.
    fn show_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pending = None;
        let several = self.selection(cx);
        let make = self.page_of_several.clone().filter(|_| several.len() > 1);
        if let Some(page) = make.and_then(|make| make(&several, window, cx)) {
            self.details.update(cx, |details, cx| details.set_content(Some(page), cx));
            if self.shown.take().is_some() {
                cx.emit(MasterDetailsEvent::Shown(None));
            }
            return cx.notify();
        }
        let selected = self.selected(cx).filter(|id| find(&self.nodes, id).is_some());
        if selected == self.shown && (selected.is_none() || self.details.read(cx).content().is_some()) {
            return;
        }
        let page = selected.as_ref().map(|id| match self.pages.get(id) {
            Some(page) => page.clone(),
            None => {
                let page = (self.make_page)(id, window, cx);
                self.pages.insert(id.clone(), page.clone());
                page
            }
        });
        self.details.update(cx, |details, cx| details.set_content(page, cx));
        self.shown = selected.clone();
        cx.emit(MasterDetailsEvent::Shown(selected));
        cx.notify();
    }

    fn enabled_actions(&self, cx: &App) -> Vec<(MasterAction<K>, bool)> {
        let selected = self.selection(cx);
        self.actions.iter().map(|action| (action.clone(), (action.is_enabled)(&selected, cx))).collect()
    }

    /// The actions in the tree's menu.
    pub(crate) fn menu_entries(&self, cx: &App) -> Vec<MenuEntry> {
        let actions = self.enabled_actions(cx);
        let icon = |icon: &SharedString| MenuIcon::Path(icon.clone());
        let entry = |(index, (action, enabled)): (usize, &(MasterAction<K>, bool))| {
            let submenu = match &action.does {
                Does::Run(_) => None,
                Does::Offer(choices, ..) => {
                    let item = |choice: &Choice| MenuItem {
                        icon: choice.icon.as_ref().map_or(MenuIcon::None, icon),
                        ..MenuItem::new(format!("{index}:{}", choice.id), choice.text.clone())
                    };
                    Some(choices.iter().map(|choice| MenuEntry::Item(item(choice))).collect())
                }
            };
            MenuEntry::Item(MenuItem {
                icon: icon(&action.icon),
                enabled: *enabled,
                shortcut: action.shortcut.as_ref().map(key_text),
                submenu,
                ..MenuItem::new(index.to_string(), action.text.clone())
            })
        };
        actions.iter().enumerate().map(entry).collect()
    }

    /// Shows the tree's menu.
    pub fn show_menu(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let entries = self.menu_entries(cx);
        if entries.is_empty() {
            return;
        }
        let choose = |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
            let (index, choice) = id.split_once(':').map_or((id.as_ref(), None), |(index, choice)| (index, Some(choice)));
            let Some(action) = index.parse::<usize>().ok().and_then(|index| this.actions.get(index)) else { return };
            let does = action.does.clone();
            // It may change this list, which is taken here.
            window.defer(cx, {
                let choice = choice.map(|choice| SharedString::from(choice.to_owned()));
                move |window, cx| match (does, choice) {
                    (Does::Run(run), _) => run(window, cx),
                    (Does::Offer(.., choose), Some(choice)) => choose(&choice, window, cx),
                    _ => {}
                }
            });
        };
        ContextMenu::show(self, |this| &mut this.menu, entries, position, choose, window, cx);
    }

    /// Shows what the action with this index offers, or chooses the only choice.
    pub fn offer_at(&mut self, index: usize, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(action) = self.actions.get(index).cloned() {
            self.offer(&action, position, window, cx);
        }
    }

    /// The popup of a group's action, under its button.
    fn offer(&mut self, action: &MasterAction<K>, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Does::Offer(choices, preselected, choose) = &action.does else { return };
        let choose = choose.clone();
        // `ListPopupImpl.tryToAutoSelect`.
        if let [only] = choices.as_slice() {
            let id = only.id.clone();
            return window.defer(cx, move |window, cx| choose(&id, window, cx));
        }
        let item = |choice: &Choice| ListItem { icon: choice.icon.clone(), ..ListItem::new(choice.id.clone(), choice.text.clone()) };
        let entries = choices.iter().map(|choice| ListEntry::Item(item(choice))).collect();
        let chosen = move |_: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
            let choose = choose.clone();
            window.defer(cx, move |window, cx| choose(&id, window, cx));
        };
        let style = ListStyle { initial_index: Some(*preselected), ..ListStyle::actions() };
        let title = Some(action.text.clone());
        ContextMenu::show_list_with(self, |this| &mut this.menu, title, entries, position, style, chosen, window, cx);
    }

    /// The toolbar, and what its keys do.
    fn toolbar(&self, cx: &mut Context<Self>) -> (gpui::AnyElement, crate::toolbar_decorator::ButtonKeys) {
        let mut toolbar = ToolbarDecorator::buttons_only("master-details");
        for (action, enabled) in self.enabled_actions(cx) {
            let (icon, text, shortcut) = (action.icon.clone(), action.text.clone(), action.shortcut.clone());
            let extra = match &action.does {
                Does::Run(run) => {
                    let run = run.clone();
                    ExtraAction::new(icon, text, move |_, window, cx| run(window, cx))
                }
                Does::Offer(..) => {
                    let this = cx.weak_entity();
                    let tree = self.tree.clone();
                    ExtraAction::new(icon, text, move |bounds, window, cx| {
                        let at_row = tree.read(cx).popup_location().filter(|_| bounds.size.width == gpui::px(0.));
                        let position = at_row.unwrap_or_else(|| bounds.bottom_left());
                        this.update(cx, |this, cx| this.offer(&action, position, window, cx)).ok();
                    })
                }
            };
            toolbar = toolbar.extra_action(extra.shortcut(shortcut).enabled(enabled));
        }
        toolbar.actions_panel(cx)
    }
}

impl<K: TreeId> Render for MasterDetails<K> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (toolbar, press) = self.toolbar(cx);
        let tree = div()
            .flex_1()
            .min_h_0()
            // `AutoScrollToSourceHandler.onMouseClicked`: a click doesn't wait.
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if this.pending.is_some() {
                        this.show_selected(window, cx);
                    }
                }),
            )
            .on_key_down(move |event, window, cx| {
                if press(&event.keystroke, window, cx) {
                    cx.stop_propagation();
                }
            })
            .child(self.tree.clone());
        let left = div().size_full().flex().flex_col().child(toolbar).child(tree);
        let this = cx.weak_entity();
        let moved = move |share: f32, cx: &mut App| {
            this.update(cx, |this, cx| {
                this.share = share;
                cx.emit(MasterDetailsEvent::Moved(share));
                cx.notify();
            })
            .ok();
        };
        let splitter = Splitter::new("master-details-splitter", false, self.share, left, self.details.clone());
        let least_page = self.details.read(cx).least_width(window, cx);
        let splitter = splitter.minimum_sizes(LEAST_TREE_WIDTH, least_page).on_moved(moved);
        div().relative().size_full().child(splitter).children(self.menu.render(window))
    }
}

fn find<'a, K: PartialEq>(nodes: &'a [MasterNode<K>], id: &K) -> Option<&'a MasterNode<K>> {
    nodes.iter().find_map(|node| if node.id == *id { Some(node) } else { find(&node.children, id) })
}

fn find_mut<'a, K: PartialEq>(nodes: &'a mut [MasterNode<K>], id: &K) -> Option<&'a mut MasterNode<K>> {
    nodes.iter_mut().find_map(|node| if node.id == *id { Some(node) } else { find_mut(&mut node.children, id) })
}

/// The group an item is in, and its place there.
fn place<K: PartialEq + Clone>(nodes: &[MasterNode<K>], parent: Option<&K>, id: &K) -> Option<(Option<K>, usize)> {
    match nodes.iter().position(|node| node.id == *id) {
        Some(index) => Some((parent.cloned(), index)),
        None => nodes.iter().find_map(|node| place(&node.children, Some(&node.id), id)),
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, px, size};

    use super::*;

    #[gpui::test]
    fn groups_keep_their_order_and_paths(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (list, mut cx) = cx.add_window_view(|window, cx| {
            let mut list = MasterDetails::new("Nothing", |_: &u8, _, cx| cx.new(|_| gpui::Empty).into(), window, cx);
            let shared = MasterNode::new(1, "Shared").children(vec![MasterNode::new(2, "b"), MasterNode::new(3, "a")]);
            list.set_nodes(vec![shared, MasterNode::new(4, "Local")], cx);
            list
        });
        let cx = &mut cx;
        cx.simulate_resize(size(px(620.), px(220.)));
        let ids = |list: &MasterDetails<u8>| -> Vec<(u8, Vec<u8>)> {
            list.nodes().iter().map(|node| (node.id, node.children.iter().map(|child| child.id).collect())).collect()
        };
        list.update_in(cx, |list, window, cx| {
            assert_eq!(ids(list), [(4, vec![]), (1, vec![3, 2])]);
            list.add_node(MasterNode::new(5, "a2"), Some(&1), cx);
            assert_eq!(ids(list), [(4, vec![]), (1, vec![3, 5, 2])]);
            assert_eq!(list.path(&5).as_deref(), Some("Shared|a2"));
            list.select_path(Some("Shared|a2"), window, cx);
            assert_eq!((list.selected(cx), list.shown()), (Some(5), Some(&5)));
            // The next one, then the one before, then none in the group: nothing changes for the others.
            list.remove(&[5], window, cx);
            assert_eq!(list.selected(cx), Some(2));
            list.remove(&[2], window, cx);
            assert_eq!(list.selected(cx), Some(3));
            list.select_path(Some("Gone"), window, cx);
            assert_eq!(list.selected(cx), Some(4));
            assert_eq!(list.check_names("Scope", window, cx), None);
            list.add_node(MasterNode::new(6, "Local"), None, cx);
            assert_eq!(list.check_names("Scope", window, cx).as_deref(), Some("Scope with the name 'Local' already exists"));
            // The one selected has that name already.
            assert_eq!(list.selected(cx), Some(4));
            list.update_node(&3, |node| node.name = " ".into(), cx);
            list.remove(&[6], window, cx);
            assert_eq!(list.check_names("Scope", window, cx).as_deref(), Some("Name should contain non-space characters"));
            assert_eq!(list.selected(cx), Some(3));
        });
    }

    #[gpui::test]
    fn selecting_an_item_opens_its_group(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let (list, mut cx) = cx.add_window_view(|window, cx| {
            let mut list = MasterDetails::new("Nothing", |_: &u8, _, cx| cx.new(|_| gpui::Empty).into(), window, cx);
            let group = |id, name: &'static str| MasterNode::new(id, name).children(vec![MasterNode::new(id + 1, "Item")]);
            list.set_nodes(vec![group(1, "First"), group(3, "Second")], cx);
            list
        });
        let cx = &mut cx;
        let mut open_after = |selected| {
            list.update_in(cx, |list, window, cx| {
                list.select(Some(selected), window, cx);
                let tree = list.tree.read(cx);
                [1, 3].map(|group| tree.is_expanded(&group))
            })
        };
        assert_eq!(open_after(2), [true, false]);
        // A group opens itself, and the others stay open.
        assert_eq!(open_after(3), [true, true]);
    }

    #[gpui::test]
    fn an_action_offers_a_list_unless_there_is_one_choice(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let chosen: Rc<std::cell::RefCell<Vec<SharedString>>> = Rc::default();
        let (list, mut cx) =
            cx.add_window_view(|window, cx| MasterDetails::new("Nothing", |_: &u8, _, cx| cx.new(|_| gpui::Empty).into(), window, cx));
        let cx = &mut cx;
        let mut offer = |names: &[&'static str], keys: &str| {
            let choices = names.iter().map(|name| Choice { id: (*name).into(), text: (*name).into(), icon: None }).collect();
            let log = chosen.clone();
            let add = MasterAction::group("expui/general/add.svg", "Add", choices, move |id, _, _| log.borrow_mut().push(id.clone()));
            list.update_in(cx, |list, window, cx| {
                list.set_actions(vec![add.preselected(1)], cx);
                let action = list.actions[0].clone();
                list.offer(&action, Point::default(), window, cx);
            });
            cx.run_until_parked_with_frame();
            let windows = cx.update(|window, cx| (cx.windows(), window.window_handle()));
            if let Some(popup) = windows.0.iter().find(|window| **window != windows.1) {
                gpui::VisualTestContext::from_window(*popup, cx).simulate_keystrokes(keys);
                cx.run_until_parked_with_frame();
            }
            (windows.0.len(), chosen.take())
        };
        assert_eq!(offer(&["First", "Second", "Third"], "enter"), (2, vec!["Second".into()]));
        assert_eq!(offer(&["First", "Second", "Third"], "up enter"), (2, vec!["First".into()]));
        assert_eq!(offer(&["Only"], "enter"), (1, vec!["Only".into()]));
    }

    #[gpui::test]
    fn several_items_can_have_a_page_together(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let together: Rc<std::cell::RefCell<Vec<Vec<u8>>>> = Rc::default();
        let made = together.clone();
        let (list, mut cx) = cx.add_window_view(|window, cx| {
            let mut list = MasterDetails::new("Nothing", |_: &u8, _, cx| cx.new(|_| gpui::Empty).into(), window, cx);
            list.set_nodes((1..4).map(|id| MasterNode::new(id, id.to_string())).collect(), cx);
            list.set_page_of_several(move |ids, _, cx| {
                made.borrow_mut().push(ids.to_vec());
                (!ids.contains(&3)).then(|| cx.new(|_| gpui::Empty).into())
            });
            list
        });
        let cx = &mut cx;
        cx.simulate_resize(size(px(620.), px(220.)));
        cx.run_until_parked_with_frame();
        let mut shown = |ids: &[u8]| {
            let paths = ids.to_vec();
            list.update(cx, |list, cx| list.tree.update(cx, |tree, cx| tree.select_many(paths, cx)));
            cx.advance_clock(PAGE_DELAY);
            cx.run_until_parked_with_frame();
            list.read_with(cx, |list, cx| (list.shown, list.details.read(cx).content().map(AnyView::entity_id)))
        };
        let (first, page) = shown(&[1]);
        assert_eq!(first, Some(1));
        let (none, both) = shown(&[1, 2]);
        assert_eq!(none, None);
        assert_ne!(both, page);
        assert_eq!(shown(&[1]), (Some(1), page));
        // They have none, so the first one's shows.
        assert_eq!(shown(&[2, 3]).0, Some(2));
        assert_eq!(*together.borrow(), [vec![1, 2], vec![2, 3]]);
    }
}
