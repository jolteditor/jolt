// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/KeymapPanel.java
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/KeymapPanelUi.java
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/KeymapSelector.java
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/ActionsTree.java
// - platform/platform-impl/src/com/intellij/openapi/keymap/impl/ui/ActionsTreeUtil.java
// - platform/platform-impl/src/com/intellij/packageDependencies/ui/TreeExpansionMonitor.java

//! The Keymap page: the actions as a tree of their groups with their shortcuts, a filter by text
//! or by shortcut, and an action's shortcuts added, removed and reset from its popup.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Point,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window, canvas, div, point, px,
};
use jolt_actions::{ActionDef, ActionSystem, Group, KeyStroke, MAC_KEYMAP, Node, Shortcut, ShortcutRestrictions};
use jolt_ui::colored_text::{ColoredCell, Fragment, fragments_width};
use jolt_ui::field_extensions::Extension;
use jolt_ui::form::BorderedField;
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::link_label::LinkLabel;
use jolt_ui::linked_label::{LabelPart, LinkedLabel};
use jolt_ui::list_popup::from_menu;
use jolt_ui::popup_menu::{ActionTexts, ContextMenu, MenuEntry, MenuItem};
use jolt_ui::search_history::{SearchHistory, SearchHistoryEvent};
use jolt_ui::shortcut_text::{ShortcutKeys, ShortcutsCell};
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_ui::tree::{CellPainter, CellState, Tree, TreeEvent, TreeLayout, TreeNode, TreeRow};
use jolt_ui::{ActionButton, ActiveTheme as _, PerformAction, UiSettings, action_toolbar};

use crate::keyboard_shortcut_dialog::message;
use crate::keymap::{Keymaps, Overrides, shortcut_text, strokes};
use crate::keymap_schemes::KeymapSchemes;
use crate::schemes_panel::{Scheme, SchemesEvent, SchemesPanel, SchemesStyle};
use crate::search::{is_component_highlighted, marked_ranges};
use crate::shortcut_filtering_panel::{FilteringEvent, ShortcutFilteringPanel};
use crate::system_shortcuts::{Conflict, SystemShortcuts};

/// The page's margin (`ConfigurableCardPanel`: `(11, 16, 16, 16)`).
const TOP: f32 = 11.;
const SIDE: f32 = 16.;
const BOTTOM: f32 = 16.;
/// `KeymapSelector.createTopComponent`: the gaps above, before and below the link, and an
/// `ActionLink`'s focus inset.
const LINK_TOP: f32 = 5.;
const LINK_LEFT: f32 = 2. + 1.;
const LINK_BOTTOM: f32 = 12.;
/// The separator under the schemes (`JSeparator`): its height, and its line's place in it.
const SEPARATOR_HEIGHT: f32 = 3.;
/// `FlowLayout(LEFT, 0, 5)`: above and below what the system shortcuts' conflicts panel has.
const CONFLICTS_GAP: f32 = 5.;
/// The tree's scroll pane's border.
const BORDER: f32 = 1.;
/// `EmptyIcon.ICON_18`: an action's icon slot.
const ICON_SLOT: f32 = 18.;
/// `FilterComponent.onChange` and `KeymapPanelUi`'s own alarm after it.
const CHANGE_DELAY: Duration = Duration::from_millis(100);
const FILTER_DELAY: Duration = Duration::from_millis(300);
/// `FilterComponent("KEYMAP", 5)`.
const FILTER_HISTORY_KEY: &str = "KEYMAP";
/// The separator between a node's names in its path (`Group.SETTINGS_GROUP_SEPARATOR`).
const PATH_SEPARATOR: &str = " | ";
/// `fillConflictsPanel`: how many conflicts are named.
const NAMED_CONFLICTS: usize = 3;
const FOLDER: &str = "expui/nodes/folder.svg";
const IDE_BUNDLE: &str = "messages.IdeBundle";

/// The entries of an action's popup.
const ADD_KEYBOARD: &str = "add.keyboard.shortcut";
const ADD_MOUSE: &str = "add.mouse.shortcut";
const ADD_ABBREVIATION: &str = "add.abbreviation";
const REMOVE: &str = "remove.";
const REMOVE_ALL: &str = "remove.all";
const RESET: &str = "reset";

/// What a row shows of its node.
#[derive(Clone, Debug, Default)]
struct RowData {
    separator: bool,
    /// The action's id, or the group's if it has one (`getSelectedActionId`).
    id: Option<String>,
    group: bool,
    text: SharedString,
    icon: Option<SharedString>,
    /// `isShortcutCustomized`, `areGroupShortcutsCustomized`.
    changed: bool,
    /// The action whose shortcuts it takes: its id and text.
    bound: Option<(String, SharedString)>,
    description: Option<SharedString>,
    shortcuts: Vec<ShortcutKeys>,
}

/// The tree's nodes by their paths, which the renderer reads.
#[derive(Default)]
struct Model {
    rows: HashMap<String, RowData>,
    filter: String,
}

/// Builds the tree of nodes and their rows.
struct ModelBuilder<'a> {
    system: &'a ActionSystem,
    edits: &'a Overrides,
    bindings: HashMap<&'a str, &'a str>,
    rows: HashMap<String, RowData>,
}

impl ModelBuilder<'_> {
    fn action_text(&self, id: &str) -> SharedString {
        self.system.action_name(id).into()
    }

    fn shortcuts(&self, id: &str) -> Vec<ShortcutKeys> {
        self.system.keymap.shortcuts(id).iter().map(|shortcut| jolt_ui::keymap_text::shortcut_keys(&strokes(shortcut))).collect()
    }

    fn action(&self, id: &str) -> RowData {
        let def = self.system.registry.get(id);
        let bound = (!self.system.own.lists(id)).then(|| self.bindings.get(id)).flatten();
        RowData {
            separator: false,
            id: Some(id.to_owned()),
            group: false,
            text: self.action_text(id),
            icon: def.and_then(|def| def.icon.as_deref()).and_then(jolt_icons::action_icon).map(SharedString::from),
            changed: self.edits.0.contains_key(id),
            bound: bound.filter(|id| self.system.registry.get(id).is_some()).map(|id| ((*id).to_owned(), self.action_text(id))),
            description: def.and_then(|def| def.description.clone()).filter(|text| !text.is_empty()).map(SharedString::from),
            shortcuts: self.shortcuts(id),
        }
    }

    /// The nodes of a group's children under `path`, and whether any is customized.
    fn children(&mut self, group: &Group, path: &str) -> (Vec<TreeNode<String>>, bool) {
        let mut nodes = Vec::new();
        let mut changed = false;
        for (index, child) in group.children.iter().enumerate() {
            let name = match child {
                Node::Separator => format!("\u{0}{index}"),
                Node::Action(id) => id.clone(),
                Node::Group(group) => group.id.clone().unwrap_or_else(|| group.name.clone()),
            };
            let mut id = if path.is_empty() { name } else { format!("{path}{PATH_SEPARATOR}{name}") };
            // The same action twice in a group.
            if self.rows.contains_key(&id) {
                id = format!("{id}\u{0}{index}");
            }
            let (data, node) = match child {
                Node::Separator => (RowData { separator: true, ..RowData::default() }, TreeNode::leaf(id.clone())),
                Node::Action(action) => (self.action(action), TreeNode::leaf(id.clone())),
                Node::Group(group) => {
                    let (children, any) = self.children(group, &id);
                    let data = RowData {
                        id: group.id.clone(),
                        group: true,
                        text: group.name.clone().into(),
                        icon: Some(FOLDER.into()),
                        changed: any || group.id.as_ref().is_some_and(|id| self.edits.0.contains_key(id)),
                        shortcuts: group.id.as_deref().map(|id| self.shortcuts(id)).unwrap_or_default(),
                        ..RowData::default()
                    };
                    let leaf = children.is_empty();
                    (data, TreeNode { id: id.clone(), leaf, children })
                }
            };
            changed |= data.changed;
            self.rows.insert(id, data);
            nodes.push(node);
        }
        (nodes, changed)
    }
}

/// `ActionsTreeUtil.createActionFilter`: whether an action's text, description or id answers the
/// filter.
fn answers(def: &ActionDef, name: &str, filter: &str, force: bool) -> bool {
    let test = |text: &str| is_component_highlighted(text, filter, force) || text.to_lowercase().contains(&filter.to_lowercase());
    test(name) || def.description.as_deref().is_some_and(test) || test(&def.id)
}

/// `Shortcut.startsWith`.
fn starts_with(shortcut: &Shortcut, start: &Shortcut) -> bool {
    shortcut.first == start.first && (start.second.is_none() || shortcut.second == start.second)
}

/// `ActionsTree.reset`'s tree: with a text, the actions that have all its words, or if none has,
/// any of them; else with a shortcut, those that have one starting with it. With `base`, only
/// those that have one of its strokes.
fn filtered_group(system: &ActionSystem, filter: &str, shortcut: Option<&Shortcut>, base: Option<&HashSet<KeyStroke>>) -> Group {
    // `createKeymapConflictsActionFilter`, combined with the others (`combineWithBaseFilter`).
    let in_base = |def: &ActionDef| base.is_none_or(|base| system.keymap.shortcuts(&def.id).iter().any(|own| base.contains(&own.first)));
    if !filter.is_empty() {
        let tree = |force: bool| {
            let accepts = |def: &ActionDef| in_base(def) && answers(def, &system.action_name(&def.id), filter, force);
            system.filtered_main_group(&accepts, &|name| is_component_highlighted(name, filter, force))
        };
        let tree_of_all = tree(true);
        return if tree_of_all.has_ids() { tree_of_all } else { tree(false) };
    }
    match shortcut {
        Some(start) => {
            let accepts =
                |def: &ActionDef| in_base(def) && system.keymap.shortcuts(&def.id).iter().any(|shortcut| starts_with(shortcut, start));
            system.filtered_main_group(&accepts, &|_| false)
        }
        None if base.is_some() => system.filtered_main_group(&in_base, &|_| false),
        None => system.main_group(),
    }
}

/// `TreeExpansionMonitor`: what the user expanded and selected, brought back once a filter is gone.
/// It knows a node by its instance, so collapsing one forgets only what was expanded since the tree
/// was last built.
#[derive(Default)]
struct ExpansionMonitor {
    expanded: HashSet<(u64, String)>,
    /// The tree's build.
    build: u64,
    selection: Option<String>,
}

impl ExpansionMonitor {
    fn expand(&mut self, ids: impl IntoIterator<Item = String>) {
        let build = self.build;
        self.expanded.extend(ids.into_iter().map(|id| (build, id)));
    }

    fn collapse(&mut self, id: &str) {
        let below = format!("{id}{PATH_SEPARATOR}");
        self.expanded.retain(|(build, other)| *build != self.build || (other != id && !other.starts_with(&below)));
    }
}

pub struct KeymapPage {
    /// The keymaps with the changes made here (`KeymapSchemeManager`), and the bundled keymap the
    /// selected one is or is based on.
    keymaps: KeymapSchemes,
    bundled: Rc<ActionSystem>,
    model: Rc<RefCell<Model>>,
    /// The action to select once the page shows.
    wanted_action: Option<String>,
    tree: Entity<Tree<String>>,
    monitor: ExpansionMonitor,
    /// While not 0 the monitor remembers nothing (`freeze`).
    frozen: usize,
    schemes: Entity<SchemesPanel>,
    filter: Entity<TextField>,
    filter_history: Entity<SearchHistory>,
    /// The filter the tree shows (`myFilter`).
    applied_filter: String,
    /// Bumped by each change, which replaces a filtering that waits.
    filter_request: u64,
    filtering: Entity<ShortcutFilteringPanel>,
    system_shortcuts: Rc<SystemShortcuts>,
    /// The system's shortcuts the selected keymap has too.
    conflicts: Vec<Conflict>,
    /// `myShowOnlyConflicts`.
    only_conflicts: bool,
    menu: ContextMenu,
    width: f32,
    bounds: Rc<std::cell::Cell<Bounds<Pixels>>>,
}

fn ide_message(key: &str, args: &[&str], cx: &App) -> SharedString {
    ActionTexts::message(IDE_BUNDLE, key, args, cx).unwrap_or_default()
}

impl KeymapPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let bundled = cx.try_global::<Keymaps>().map(|keymaps| keymaps.bundled.clone());
        let bundled = bundled.unwrap_or_else(|| ActionSystem::load_bundled(MAC_KEYMAP).into());
        let model: Rc<RefCell<Model>> = Default::default();
        let page = cx.weak_entity();
        let tree = cx.new(|cx| {
            let layout = TreeLayout::from_theme(cx);
            let (cells, widths, enter) = (model.clone(), model.clone(), model.clone());
            let inherited = ide_message("uses.shortcut.of", &[], cx);
            let label = inherited.clone();
            let mut tree = Tree::new(layout, move |row, state, _, cx| render_row(&cells.borrow(), &page, row, state, &label, cx), cx);
            tree.set_shrinking_rows(move |row, window, cx| {
                let model = widths.borrow();
                let Some(data) = model.rows.get(&row.id).filter(|row| !row.separator) else { return 0. };
                let height = TreeLayout::from_theme(cx).row_height;
                shortcuts_cell(data, &model.filter, &inherited, false, false, height, cx).preferred_width(window, cx)
            });
            // `EditShortcutAction`, registered on the tree with Enter while an id is selected.
            // `ActionsTree.getPath`.
            let copied = model.clone();
            tree.set_copied_text(move |path, _| {
                let model = copied.borrow();
                let rows: Vec<_> = path.iter().filter_map(|id| model.rows.get(id)).collect();
                match rows.last() {
                    Some(row) if !row.separator => {
                        rows.iter().map(|row| row.text.as_ref()).collect::<Vec<_>>().join(crate::dialog::SETTINGS_GROUP_SEPARATOR)
                    }
                    _ => String::new(),
                }
            });
            tree.set_enter_rows(move |id| enter.borrow().rows.get(id).is_some_and(|row| row.id.is_some()));
            tree
        });
        cx.subscribe(&tree, |this, _, event: &TreeEvent<String>, cx| match event {
            TreeEvent::ExpansionChanged(id) if this.frozen == 0 => this.remember_expansion(id, cx),
            TreeEvent::SelectionChanged(id) => {
                if this.frozen == 0 {
                    this.monitor.selection = id.clone();
                }
                cx.notify();
            }
            _ => {}
        })
        .detach();
        let filter = cx.new(TextField::new);
        cx.subscribe(&filter, |this, _, _: &TextFieldEvent, cx| this.request_filter(CHANGE_DELAY + FILTER_DELAY, cx)).detach();
        let filter_history = crate::storage::search_history(&filter, FILTER_HISTORY_KEY, cx);
        cx.subscribe(&filter_history, |this, _, event: &SearchHistoryEvent, cx| {
            if matches!(event, SearchHistoryEvent::Chosen) {
                this.request_filter(FILTER_DELAY, cx);
            }
        })
        .detach();
        let filtering = cx.new(ShortcutFilteringPanel::new);
        cx.subscribe(&filtering, |this, _, event: &FilteringEvent, cx| {
            if matches!(event, FilteringEvent::Changed) {
                this.filter_by_shortcut(cx);
            }
        })
        .detach();
        let schemes = cx.new(|cx| SchemesPanel::new(SchemesStyle { bold_if_fixed: true, ..SchemesStyle::default() }, cx));
        cx.subscribe(&schemes, |this, _, event: &SchemesEvent, cx| this.schemes_event(event, cx)).detach();
        let mut page = Self {
            bundled,
            keymaps: KeymapSchemes::default(),
            model,
            wanted_action: None,
            tree,
            monitor: ExpansionMonitor::default(),
            frozen: 0,
            schemes,
            filter,
            filter_history,
            applied_filter: String::new(),
            filter_request: 0,
            filtering,
            system_shortcuts: SystemShortcuts::read().into(),
            conflicts: Vec::new(),
            only_conflicts: false,
            menu: ContextMenu::default(),
            width: 0.,
            bounds: Default::default(),
        };
        page.reset(cx);
        page
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        self.keymaps != KeymapSchemes::get(cx).checked(&self.bundled)
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        cx.set_global(self.keymaps.clone());
        cx.notify();
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.keymaps = KeymapSchemes::get(cx).checked(&self.bundled);
        self.keymap_changed(cx);
    }

    /// `KeymapSelector.selectKeymap`: shows the keymaps, the selected one's parent beside them, and
    /// its actions.
    fn keymap_changed(&mut self, cx: &mut Context<Self>) {
        let parent = self.keymaps.active_parent();
        if self.bundled.own.name != parent {
            self.bundled = self.bundled.with_keymap(parent).into();
        }
        let names = self.keymaps.names(&self.bundled);
        let selected = names.iter().position(|name| *name == self.keymaps.active).unwrap_or(0);
        let schemes = names
            .iter()
            .map(|name| {
                let custom = self.keymaps.custom(name);
                Scheme {
                    name: name.clone().into(),
                    display_name: self.keymaps.presentable_name(name).into(),
                    description: custom.is_none().then(|| crate::keymap_schemes::description(name, cx)),
                    indent: custom.is_some().into(),
                    own: custom.is_some(),
                    restorable: custom.is_some(),
                    differs: custom.is_some_and(|keymap| !keymap.edits.0.is_empty()),
                    ..Scheme::default()
                }
            })
            .collect();
        let info = self.keymaps.active_custom().and_then(|keymap| {
            let parent = self.keymaps.presentable_name(&keymap.parent);
            ActionTexts::message("messages.KeyMapBundle", "based.on.keymap.label", &[&parent], cx)
        });
        self.schemes.update(cx, |panel, cx| panel.set_schemes(schemes, selected, info, cx));
        let edits = self.keymaps.edits();
        let edited = |id: &str| edits.0.contains_key(id);
        self.conflicts = self.system_shortcuts.conflicts(&edits.applied_to(&self.bundled), &self.bundled, &edited);
        self.reset_tree(cx);
    }

    fn schemes_event(&mut self, event: &SchemesEvent, cx: &mut Context<Self>) {
        match event {
            SchemesEvent::Selected(index) => {
                let Some(name) = self.keymaps.names(&self.bundled).into_iter().nth(*index) else { return };
                self.keymaps.active = name;
            }
            SchemesEvent::Duplicate(name) => self.keymaps.duplicate(name),
            SchemesEvent::Rename(name) => self.keymaps.rename(name),
            SchemesEvent::Reset => self.keymaps.mutable(&self.bundled).edits = Overrides::default(),
            SchemesEvent::Delete => self.keymaps.remove(&self.bundled),
            // Its panel has none of these.
            SchemesEvent::Export | SchemesEvent::Import | SchemesEvent::Link | SchemesEvent::Edit => {}
        }
        self.keymap_changed(cx);
    }

    /// Changes the selected keymap, or a copy of it if it is a bundled one.
    fn edit(&mut self, change: impl FnOnce(&mut Overrides, &ActionSystem), cx: &mut Context<Self>) {
        let bundled = self.bundled.clone();
        change(&mut self.keymaps.mutable(&bundled).edits, &bundled);
        self.keymap_changed(cx);
    }

    /// The selected keymap.
    fn system(&self) -> ActionSystem {
        self.keymaps.edits().applied_to(&self.bundled)
    }

    /// `ActionsTree.reset`: the tree of what the filters take, keeping what was expanded and
    /// selected; with nothing selected, the first row.
    fn reset_tree(&mut self, cx: &mut Context<Self>) {
        self.build_tree(cx);
        // The monitor isn't frozen, and hears the expanded nodes expand again (`PathsKeeper`).
        let model = self.model.borrow();
        let expanded = self.tree.read(cx).expanded().iter().filter(|id| model.rows.contains_key(*id)).cloned();
        self.monitor.expand(expanded);
    }

    /// [`Self::reset_tree`] while the monitor is frozen.
    fn build_tree(&mut self, cx: &mut Context<Self>) {
        let shortcut = self.filtering.read(cx).shortcut().cloned();
        self.build_tree_by(shortcut, cx);
    }

    fn build_tree_by(&mut self, shortcut: Option<Shortcut>, cx: &mut Context<Self>) {
        self.monitor.build += 1;
        let edits = self.keymaps.edits();
        let system = edits.applied_to(&self.bundled);
        let base = self.only_conflicts.then(|| self.conflicts.iter().map(|conflict| conflict.stroke.clone()).collect());
        let group = filtered_group(&system, &self.applied_filter, shortcut.as_ref(), base.as_ref());
        let bindings = system.registry.shortcut_bindings.iter().map(|(action, source)| (action.as_str(), source.as_str())).collect();
        let mut builder = ModelBuilder { system: &system, edits: &edits, bindings, rows: HashMap::new() };
        let (roots, _) = builder.children(&group, "");
        let rows = builder.rows;
        *self.model.borrow_mut() = Model { rows, filter: self.applied_filter.clone() };
        self.tree.update(cx, |tree, cx| tree.set_roots(roots, cx));
        // `PathsKeeper.restorePaths`: what was selected, shown, or else the first row.
        let selected = self.tree.read(cx).selected().cloned();
        self.tree.update(cx, |tree, cx| match selected {
            Some(selected) => tree.select_path(selected, cx),
            None => {
                let first = tree.rows().first().map(|row| row.id.clone());
                tree.select(first, cx);
            }
        });
        cx.notify();
    }

    /// Freezes the monitor until what the tree tells of the changes made now has been heard.
    fn freeze(&mut self, cx: &mut Context<Self>) {
        self.frozen += 1;
        let this = cx.weak_entity();
        cx.defer(move |cx| _ = this.update(cx, |this, _| this.frozen -= 1));
    }

    fn remember_expansion(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.tree.read(cx).is_expanded(&id.to_owned()) {
            self.monitor.expand([id.to_owned()]);
        } else {
            self.monitor.collapse(id);
        }
    }

    /// `TreeExpansionMonitor.restore`, over a collapsed or an expanded tree.
    fn restore(&mut self, cx: &mut Context<Self>) {
        self.freeze(cx);
        let model = self.model.borrow();
        let mut expanded: Vec<String> =
            self.monitor.expanded.iter().map(|(_, id)| id).filter(|id| model.rows.contains_key(*id)).cloned().collect();
        let selection = self.monitor.selection.clone().filter(|id| model.rows.contains_key(id));
        drop(model);
        // A `JTree` shows what is selected (`expandsSelectedPaths`).
        if let Some(id) = &selection {
            expanded.extend(id.match_indices(PATH_SEPARATOR).map(|(end, _)| id[..end].to_owned()));
        }
        self.tree.update(cx, |tree, cx| tree.expand_all_of(expanded, cx));
        if let Some(id) = selection {
            self.tree.update(cx, |tree, cx| tree.select_path_centered(id, cx));
        }
    }

    fn request_filter(&mut self, delay: Duration, cx: &mut Context<Self>) {
        self.filter_request += 1;
        let request = self.filter_request;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |this, cx| {
                if this.filter_request == request {
                    this.apply_filter(cx);
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// `FilterComponent.filter`.
    fn apply_filter(&mut self, cx: &mut Context<Self>) {
        self.freeze(cx);
        self.filtering.update(cx, |panel, cx| panel.clear(cx));
        self.applied_filter = self.filter.read(cx).text().to_owned();
        self.build_tree(cx);
        if self.applied_filter.is_empty() {
            self.tree.update(cx, |tree, cx| tree.collapse_all(cx));
            self.restore(cx);
        } else {
            self.tree.update(cx, |tree, cx| tree.expand_all(cx));
        }
    }

    /// `filterTreeByShortcut`.
    fn filter_by_shortcut(&mut self, cx: &mut Context<Self>) {
        self.freeze(cx);
        self.build_tree(cx);
        self.tree.update(cx, |tree, cx| tree.expand_all(cx));
        self.restore(cx);
    }

    /// `FindByShortcutAction`.
    fn find_by_shortcut(&mut self, button: &Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.filter.read(cx).text().is_empty() {
            self.filter.update(cx, |field, cx| field.set_text("", cx));
        }
        self.reset_tree(cx);
        // The toolbar, whose first button this is.
        let insets = action_toolbar::insets(cx.theme());
        let toolbar = Bounds::new(
            point(button.left() - px(insets.left), button.top() - px(insets.top)),
            gpui::size(px(right_toolbar_width(cx)), px(action_toolbar::height(cx.theme()))),
        );
        ShortcutFilteringPanel::show(&self.filtering.clone(), toolbar, window, cx);
    }

    /// `ClearFilteringAction`.
    fn clear_filtering(&mut self, cx: &mut Context<Self>) {
        self.freeze(cx);
        self.filtering.update(cx, |panel, cx| panel.clear(cx));
        self.applied_filter = String::new();
        self.build_tree(cx);
        self.tree.update(cx, |tree, cx| tree.collapse_all(cx));
        self.restore(cx);
    }

    /// `showConflictsAction`, and the panel's link to more: whether the tree has only the actions with
    /// a shortcut of the system. It drops the other filters, though their fields keep them.
    fn show_only_conflicts(&mut self, only: bool, cx: &mut Context<Self>) {
        self.only_conflicts = only;
        self.applied_filter = String::new();
        self.build_tree_by(None, cx);
        if only {
            self.expand_all(cx);
        } else {
            self.collapse_all(cx);
        }
    }

    /// The system's shortcuts changed (`processSystemShortcutsChanged`).
    fn read_system_shortcuts(&mut self, cx: &mut Context<Self>) {
        let shortcuts = SystemShortcuts::read();
        if shortcuts != *self.system_shortcuts {
            self.system_shortcuts = shortcuts.into();
            self.keymap_changed(cx);
        }
    }

    fn expand_all(&mut self, cx: &mut Context<Self>) {
        self.tree.update(cx, |tree, cx| tree.expand_all(cx));
        let model = self.model.borrow();
        self.monitor.expand(model.rows.iter().filter(|(_, row)| row.group).map(|(id, _)| id.clone()));
    }

    fn collapse_all(&mut self, cx: &mut Context<Self>) {
        self.tree.update(cx, |tree, cx| tree.collapse_to_top(cx));
        let expanded = self.tree.read(cx).expanded().clone();
        let build = self.monitor.build;
        self.monitor.expanded.retain(|(of, id)| *of != build || expanded.contains(id));
    }

    /// Selects an action once the page shows (`selectAction`).
    pub fn select_action_when_shown(&mut self, id: &str, cx: &mut Context<Self>) {
        self.wanted_action = Some(id.to_owned());
        cx.notify();
    }

    /// `ActionsTree.selectAction`: the action where it first is in the tree, in view.
    fn select_action(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        fn path_to(nodes: &[TreeNode<String>], model: &Model, id: &str, path: &mut Vec<String>) -> bool {
            nodes.iter().any(|node| {
                path.push(node.id.clone());
                let found =
                    model.rows.get(&node.id).is_some_and(|row| row.id.as_deref() == Some(id)) || path_to(&node.children, model, id, path);
                if !found {
                    path.pop();
                }
                found
            })
        }
        let mut path = Vec::new();
        if !path_to(self.tree.read(cx).roots(), &self.model.borrow(), id, &mut path) {
            return;
        }
        let Some(target) = path.pop() else { return };
        self.monitor.expand(path.iter().cloned());
        self.tree.update(cx, |tree, cx| {
            tree.expand_all_of(path, cx);
            tree.select_path_centered(target, cx);
        });
        let focus = self.tree.focus_handle(cx);
        window.focus(&focus, cx);
    }

    fn selected(&self, cx: &App) -> Option<RowData> {
        self.model.borrow().rows.get(self.tree.read(cx).selected()?).cloned()
    }

    fn selected_id(&self, cx: &App) -> Option<String> {
        self.selected(cx)?.id
    }

    /// `createEditActionGroup`.
    fn edit_entries(&self, id: &str, cx: &App) -> Vec<MenuEntry> {
        let restrictions = ShortcutRestrictions::for_action(id);
        let text = |key: &str, args: &[&str]| ide_message(key, args, cx);
        let item = |id: &str, text: SharedString| MenuEntry::Item(MenuItem::new(id.to_owned(), text));
        let unported = |id: &str, text: SharedString| MenuEntry::Item(MenuItem { unported: true, ..MenuItem::new(id.to_owned(), text) });
        let mut entries = Vec::new();
        if restrictions.allow_keyboard_shortcut {
            entries.push(item(ADD_KEYBOARD, text("action.Anonymous.text.add.keyboard.shortcut", &[])));
        }
        if restrictions.allow_mouse_shortcut {
            entries.push(unported(ADD_MOUSE, text("action.Anonymous.text.add.mouse.shortcut", &[])));
        }
        if restrictions.allow_abbreviation {
            entries.push(unported(ADD_ABBREVIATION, text("action.Anonymous.text.add.abbreviation", &[])));
        }
        entries.push(MenuEntry::Separator);
        let system = self.system();
        let shortcuts = system.keymap.shortcuts(id);
        for (index, shortcut) in shortcuts.iter().enumerate() {
            entries.push(item(&format!("{REMOVE}{index}"), text("action.text.remove.0", &[&shortcut_text(shortcut)])));
        }
        let (remove_all, reset) = (shortcuts.len() > 2, self.keymaps.edits().0.contains_key(id));
        if remove_all || reset {
            entries.push(MenuEntry::Separator);
        }
        if remove_all {
            entries.push(item(REMOVE_ALL, text("action.text.remove.all.shortcuts", &[])));
        }
        if reset {
            entries.push(item(RESET, text("action.Anonymous.text.reset.shortcuts", &[])));
        }
        jolt_ui::popup_menu::present(entries, &|_| true)
    }

    fn choose(&mut self, action: &str, choice: &str, window: &mut Window, cx: &mut Context<Self>) {
        match choice {
            ADD_KEYBOARD => self.add_shortcut(action, None, window, cx),
            REMOVE_ALL => self.edit(|edits, bundled| edits.set(action, Vec::new(), bundled), cx),
            RESET => self.edit(|edits, _| _ = edits.0.remove(action), cx),
            choice => {
                let Some(index) = choice.strip_prefix(REMOVE).and_then(|index| index.parse::<usize>().ok()) else { return };
                let shortcut = self.system().keymap.shortcuts(action).get(index).cloned();
                let Some(shortcut) = shortcut else { return };
                self.edit(|edits, bundled| edits.remove_from_action(action, &shortcut, bundled), cx);
            }
        }
    }

    /// The Add Keyboard Shortcut dialog.
    fn add_shortcut(&mut self, action: &str, selected: Option<Shortcut>, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let apply = move |edits: Overrides, cx: &mut App| {
            this.update(cx, |this, cx| this.edit(|old, _| *old = edits, cx)).ok();
        };
        let system = Some(self.system_shortcuts.clone());
        crate::keymap::add_keyboard_shortcut(action, self.keymaps.edits(), self.bundled.clone(), selected, system, window, apply, cx);
    }

    /// `editSelection`: the action's popup, at the mouse or, from the keyboard or the button, in the
    /// middle of the page (`showInBestPositionFor` the page, not its tree).
    fn show_popup(&mut self, position: Option<Point<Pixels>>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(action) = self.selected_id(cx) else { return };
        let bounds = self.bounds.get();
        let half = |length: Pixels| px((f32::from(length) / 2.).floor());
        let position = position.unwrap_or(bounds.origin + point(half(bounds.size.width), half(bounds.size.height)));
        let entries = from_menu(self.edit_entries(&action, cx));
        let title = ide_message("popup.title.edit.shortcuts", &[], cx);
        let choose = move |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
            this.choose(&action, &id, window, cx);
        };
        ContextMenu::show_list(self, |this| &mut this.menu, Some(title), entries, position, choose, window, cx);
    }

    fn show_menu(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(action) = self.selected_id(cx) else { return };
        let entries = self.edit_entries(&action, cx);
        let choose = move |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
            this.choose(&action, &id, window, cx);
        };
        ContextMenu::show(self, |this| &mut this.menu, entries, position, choose, window, cx);
    }

    /// The tree's events that open a popup, which needs the window.
    fn observe_tree(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.subscribe_in(&self.tree, window, |this, _, event: &TreeEvent<String>, window, cx| match event {
            TreeEvent::Activated(_) => this.show_popup(Some(window.mouse_position()), window, cx),
            TreeEvent::Entered(_) => this.show_popup(None, window, cx),
            TreeEvent::ContextMenu { position, .. } => this.show_menu(*position, window, cx),
            _ => {}
        })
        .detach();
    }

    /// The filter's keys: Enter filters and goes no further, and a `JTextField` does nothing with
    /// Up and Down.
    fn filter_action(&mut self, action: &PerformAction, _: &mut Window, cx: &mut Context<Self>) {
        match action.id.as_ref() {
            "EditorEnter" => {
                self.filter_history.update(cx, |history, cx| history.remember(cx));
                self.request_filter(FILTER_DELAY, cx)
            }
            "EditorUp" | "EditorDown" => {}
            _ => cx.propagate(),
        }
    }

    /// The conflicts' names and the link to more of them, with what a click on one does.
    fn render_conflicts(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let link = |text: SharedString, conflict: Option<&Conflict>| {
            let Some(conflict) = conflict else {
                return LabelPart::link(text, cx.listener(|this, _, _, cx| this.show_only_conflicts(true, cx)));
            };
            let (id, stroke) = (conflict.actions[0].clone(), conflict.stroke.clone());
            LabelPart::link(
                text,
                cx.listener(move |this, _, window, cx| {
                    // `findKeyboardShortcut`.
                    let has = |shortcut: &&Shortcut| shortcut.first == stroke || shortcut.second.as_ref() == Some(&stroke);
                    let shortcut = this.system().keymap.shortcuts(&id).iter().find(has).cloned();
                    this.add_shortcut(&id, shortcut, window, cx);
                }),
            )
        };
        self.conflicts_label(link, cx)
    }

    /// Its insets around the line about the conflicts, the widest of what doesn't get narrower: a `FlowLayout`'s least size
    /// is made of its components' preferred ones.
    pub fn minimum_width(&self, window: &Window, cx: &App) -> f32 {
        let label = self.conflicts_label(|text, _| LabelPart::Text(text), cx);
        2. * SIDE + label.map_or(0., |label| label.width(window, cx))
    }

    /// `fillConflictsPanel`, its links made by `link`: a conflict's, or without one, the link to all of them.
    fn conflicts_label(&self, link: impl Fn(SharedString, Option<&Conflict>) -> LabelPart, cx: &App) -> Option<LinkedLabel> {
        if self.conflicts.is_empty() {
            return None;
        }
        let system = self.system();
        let mut links = Vec::new();
        for conflict in self.conflicts.iter().take(NAMED_CONFLICTS) {
            if !links.is_empty() {
                links.push(LabelPart::Text(", ".into()));
            }
            let id = &conflict.actions[0];
            let text = if system.registry.get(id).is_some() { system.action_name(id) } else { id.clone() };
            links.push(link(text.into(), Some(conflict)));
        }
        let more = self.conflicts.len().saturating_sub(NAMED_CONFLICTS);
        let message = if more > 0 {
            let more = link(ide_message("more.shortcuts.link.text.with.count", &[&more.to_string()], cx), None);
            LabelPart::message(&ide_message("macos.shortcut.conflict.many", &["{0}", "{1}"], cx), vec![links, vec![more]])
        } else {
            LabelPart::message(&ide_message("macos.shortcut.conflict.few", &["{0}"], cx), vec![links])
        };
        let advice = ide_message("assign.custom.shortcuts.or.change.the.macos.system.settings", &[], cx);
        Some(LinkedLabel::new("keymap-conflicts", "expui/status/warning.svg").line(message).line(vec![LabelPart::Text(advice)]))
    }

    fn render_schemes(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let line = jolt_ui::current_theme::window::separator(cx.theme());
        let link = ActionTexts::message("messages.KeyMapBundle", "link.get.more.keymaps.in.0.plugins", &["Settings"], cx);
        let link = LinkLabel::new("more-keymaps", link.unwrap_or_default());
        div()
            .flex_none()
            .child(self.schemes.clone())
            .child(div().pt(px(LINK_TOP)).pb(px(LINK_BOTTOM)).pl(px(LINK_LEFT)).flex().child(jolt_ui::unported::wrap(link, true)))
            .child(div().h(px(SEPARATOR_HEIGHT)).child(div().mt(px(1.)).h(px(1.)).bg(line)))
    }

    fn render_toolbars(&self, width: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        use jolt_ui::icons::general;
        // `GridLayout(1, 2)`.
        let half = (width / 2.).floor();
        let filtering = self.filtering.read(cx).shortcut().is_some();
        let edit = HelpTooltip::new(message("edit.shortcut.action.text", cx))
            .shortcut(Some(jolt_ui::keymap_text::shortcut_text(&[(false, false, false, false, "enter")]).into()));
        let left = action_toolbar::ActionToolbar::new("keymap-edit")
            .button(
                ActionButton::new("keymap-expand", general::EXPAND_ALL)
                    .action("ExpandAll", None)
                    .on_click(cx.listener(|this, _, _, cx| this.expand_all(cx))),
            )
            .button(
                ActionButton::new("keymap-collapse", general::COLLAPSE_ALL)
                    .action("CollapseAll", None)
                    .on_click(cx.listener(|this, _, _, cx| this.collapse_all(cx))),
            )
            .button(
                ActionButton::new("keymap-edit-shortcut", "expui/general/edit.svg")
                    .dropdown(true)
                    .help(edit)
                    .disabled(self.selected_id(cx).is_none())
                    .on_click(cx.listener(|this, _, window, cx| this.show_popup(None, window, cx))),
            );
        let left = if self.conflicts.is_empty() {
            left
        } else {
            let pressed = jolt_ui::current_theme::action_button::pressed_background(cx.theme());
            left.button(
                ActionButton::new("keymap-show-conflicts", "expui/status/warningOutline.svg")
                    .tooltip(message("keymap.show.system.conflicts", cx))
                    .pushed(self.only_conflicts, pressed, gpui::transparent_black())
                    .on_click(cx.listener(|this, _, _, cx| this.show_only_conflicts(!this.only_conflicts, cx))),
            )
        };
        let this = cx.weak_entity();
        let find = ActionButton::new("keymap-find-shortcut", "expui/actions/shortcutFilter.svg")
            .tooltip(message("filter.shortcut.action.text", cx))
            .live(filtering, cx)
            .on_click_bounds(move |bounds, window, cx| {
                this.update(cx, |this, cx| this.find_by_shortcut(bounds, window, cx)).ok();
            });
        let clear_text = message("filter.clear.action.text", cx);
        let right = action_toolbar::ActionToolbar::new("keymap-filter").button(find);
        let right = if filtering {
            right.button(
                ActionButton::new("keymap-clear-filter", "expui/general/close.svg")
                    .tooltip(clear_text)
                    .on_click(cx.listener(|this, _, _, cx| this.clear_filtering(cx))),
            )
        } else {
            // `EmptyIcon.ICON_16`, disabled.
            right.custom(action_toolbar::BUTTON_WIDTH, move |window, cx| {
                let button = div().id("keymap-clear-disabled").relative().size_full();
                HelpTooltip::new(clear_text.clone()).install_on(button, "keymap-clear-disabled", window, cx).into_any_element()
            })
        };
        let _ = &window;
        let clear = self.filter.clone();
        let field = BorderedField::new(self.filter.clone(), half - right_toolbar_width(cx))
            .history(&self.filter_history, cx)
            .with_extension(Extension::clear(!self.filter.read(cx).text().is_empty(), move |_, cx| {
                clear.update(cx, |field, cx| field.set_text("", cx));
            }));
        div()
            .flex_none()
            .h(px(action_toolbar::height(cx.theme())))
            .flex()
            .child(div().flex_none().w(px(half)).child(left))
            .child(div().flex_none().on_action(cx.listener(Self::filter_action)).child(field))
            .child(div().flex_none().w(px(right_toolbar_width(cx))).child(right))
    }
}

/// The filter's toolbar: its two buttons between its insets.
fn right_toolbar_width(cx: &App) -> f32 {
    let insets = action_toolbar::insets(cx.theme());
    insets.left + 2. * action_toolbar::BUTTON_WIDTH + insets.right
}

/// A node's empty cell, with room for its icon while menus show icons (`showIconsInMenus`).
fn icon_cell(height: f32, cx: &App) -> ColoredCell {
    let cell = ColoredCell::new(height);
    if UiSettings::get(cx).icons_in_menus { cell.icon_slot(ICON_SLOT) } else { cell }
}

/// `KeymapsRenderer.customizeCellRenderer`: a node's cell, with its shortcuts.
fn shortcuts_cell(
    data: &RowData,
    filter: &str,
    inherited: &SharedString,
    selected: bool,
    focused: bool,
    height: f32,
    cx: &App,
) -> ShortcutsCell {
    let theme = cx.theme();
    let foreground = jolt_ui::current_theme::tree::foreground(theme);
    let color = if selected && focused {
        theme.color_chain(&["Tree.selectionForeground", "Tree.foreground", "Label.foreground"], 0xDFE1E5)
    } else if data.changed && !selected {
        // `PlatformColors.BLUE`.
        theme.color_or("Tree.modifiedItemForeground", if theme.is_dark() { 0x589DF6 } else { 0x0000FF })
    } else {
        foreground
    };
    let mut cell = icon_cell(height, cx);
    if let Some(icon) = data.icon.as_ref().filter(|_| UiSettings::get(cx).icons_in_menus) {
        cell = cell.icon(icon.clone());
    }
    let ranges = if filter.is_empty() { Vec::new() } else { marked_ranges(&data.text, filter) };
    cell = cell.append(Fragment::new(data.text.clone(), color)).highlight_matches(1, &ranges);
    if let Some((_, text)) = &data.bound {
        let gray = jolt_ui::color_util::gray();
        cell = cell.append_all(inherited_fragments(inherited, foreground)).append(Fragment::new(text.clone(), gray).underline(true));
    }
    ShortcutsCell::new(cell, data.shortcuts.clone(), height)
}

/// The text between an action's name and the one whose shortcuts it takes.
fn inherited_fragments(inherited: &SharedString, foreground: gpui::Hsla) -> [Fragment; 3] {
    [Fragment::new(" ", foreground), Fragment::new(inherited.clone(), jolt_ui::color_util::gray()), Fragment::new(" ", foreground)]
}

fn render_row(
    model: &Model,
    page: &gpui::WeakEntity<KeymapPage>,
    row: &TreeRow<String>,
    state: CellState,
    inherited: &SharedString,
    cx: &App,
) -> CellPainter {
    let Some(data) = model.rows.get(&row.id).cloned() else { return jolt_ui::tree::paint_nothing() };
    let height = state.row_height;
    if data.separator {
        // `KeymapsRenderer.doPaint`: a line over the renderer's middle, all its width.
        let color = cx.theme().color_chain(&["Popup.separatorColor", "Separator.separatorColor"], 0x33353B);
        return Rc::new(move |_, _| div().size_full().pt(px((height / 2.).floor())).child(div().h(px(1.)).bg(color)).into_any_element());
    }
    let cell = shortcuts_cell(&data, &model.filter, inherited, state.selected, state.focused, height, cx);
    let (id, page, inherited) = (SharedString::from(row.id.clone()), page.clone(), inherited.clone());
    Rc::new(move |window, cx| {
        let link = data.bound.as_ref().map(|(target, text)| {
            // `TreeLinkMouseListener`: the link's fragment takes the click.
            let foreground = jolt_ui::current_theme::tree::foreground(cx.theme());
            let before: Vec<Fragment> =
                std::iter::once(Fragment::new(data.text.clone(), foreground)).chain(inherited_fragments(&inherited, foreground)).collect();
            let left = icon_cell(height, cx).text_left() + fragments_width(&before, window, cx);
            let width = fragments_width(&[Fragment::new(text.clone(), foreground)], window, cx);
            let (page, target) = (page.clone(), target.clone());
            div().id("inherited-link").absolute().top_0().bottom_0().left(px(left)).w(px(width)).cursor_pointer().on_click(
                move |_, window, cx| {
                    page.update(cx, |page, cx| page.select_action(&target, window, cx)).ok();
                },
            )
        });
        let element = div().id(id.clone()).relative().size_full().overflow_hidden().child(cell.clone()).children(link);
        match &data.description {
            // `setToolTipText`, which the New UI shows as a help tooltip.
            Some(description) => HelpTooltip::new(description.clone()).install_on(element, id.clone(), window, cx).into_any_element(),
            None => element.into_any_element(),
        }
    })
}

impl Render for KeymapPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(id) = self.wanted_action.take() {
            self.select_action(&id, window, cx);
        }
        if self.bounds.get().size.width == px(0.) {
            self.observe_tree(window, cx);
            // JBR tells of the change; Jolt looks when the user is back from the system's settings.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.read_system_shortcuts(cx);
                }
            })
            .detach();
        }
        let theme = cx.theme();
        let border = theme.color_or("Borders.color", 0x26282C);
        let bounds = self.bounds.clone();
        div().size_full().pt(px(TOP)).px(px(SIDE)).pb(px(BOTTOM)).child(
            div()
                .relative()
                .size_full()
                .flex()
                .flex_col()
                .text_color(theme.color_or("Label.foreground", 0xD1D3D9))
                .child(self.render_schemes(cx))
                .child(self.render_toolbars(self.width, window, cx))
                .child(div().flex_1().min_h_0().border(px(BORDER)).border_color(border).child(self.tree.clone()))
                .child(div().flex_none().w_full().overflow_hidden().py(px(CONFLICTS_GAP)).flex().children(self.render_conflicts(cx)))
                .child(canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
                .children(self.menu.render(window)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(group: &Group) -> Vec<&str> {
        group.children.iter().filter_map(|child| if let Node::Group(group) = child { Some(group.name.as_str()) } else { None }).collect()
    }

    #[test]
    fn filters_by_text_and_by_shortcut() {
        let system = ActionSystem::load_bundled(MAC_KEYMAP);
        let copy = filtered_group(&system, "copy", None, None);
        assert_eq!(names(&copy)[..2], ["Editor Actions", "Main Menu"]);
        assert!(copy.action_path("$Copy", &system).is_some());
        assert!(copy.action_path("SaveAll", &system).is_none());
        // No action has both words, so either will do.
        assert!(filtered_group(&system, "copy xyzzy", None, None).action_path("$Copy", &system).is_some());
        assert!(!filtered_group(&system, "xyzzy", None, None).has_ids());
        let save = Shortcut::parse("meta S", None).unwrap();
        let by_shortcut = filtered_group(&system, "", Some(&save), None);
        assert!(by_shortcut.action_path("SaveAll", &system).is_some());
        assert!(by_shortcut.action_path("$Copy", &system).is_none());
    }

    #[test]
    fn a_shortcut_starts_with_its_first_stroke() {
        let two = Shortcut::parse("meta K", Some("meta S")).unwrap();
        let one = Shortcut::parse("meta K", None).unwrap();
        assert!(starts_with(&two, &one));
        assert!(starts_with(&two, &two));
        assert!(!starts_with(&one, &two));
    }

    #[test]
    fn a_collapse_forgets_what_the_same_tree_expanded() {
        let mut monitor = ExpansionMonitor::default();
        monitor.expand(["a".to_owned(), "a | b".to_owned(), "ab".to_owned()]);
        monitor.collapse("a");
        assert_eq!(monitor.expanded, HashSet::from([(0, "ab".to_owned())]));
        monitor.build += 1;
        monitor.collapse("ab");
        assert_eq!(monitor.expanded.len(), 1);
    }

    #[test]
    fn a_change_marks_the_groups_around_it() {
        let system = ActionSystem::load_bundled(MAC_KEYMAP);
        let mut edits = Overrides::default();
        edits.set("SaveAll", Vec::new(), &system);
        let bindings = HashMap::new();
        let mut builder = ModelBuilder { system: &system, edits: &edits, bindings, rows: HashMap::new() };
        let (nodes, changed) = builder.children(&system.main_group(), "");
        assert!(changed && !nodes.is_empty());
        let row = |path: &[&str]| {
            // The ids of groups without one are their names.
            let (mut nodes, mut found) = (&nodes, None);
            for text in path {
                let node = nodes.iter().find(|node| builder.rows[&node.id].text == **text).unwrap();
                (nodes, found) = (&node.children, Some(&builder.rows[&node.id]));
            }
            found.unwrap().changed
        };
        assert!(row(&["Main Menu"]) && row(&["Main Menu", "File"]));
        assert!(!row(&["Editor Actions"]));
    }
}
