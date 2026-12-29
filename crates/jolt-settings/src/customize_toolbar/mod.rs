// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/ui/customization/CustomizationUtil.java
// - platform/platform-impl/src/com/intellij/ide/ui/customization/CustomizableActionsPanel.java
// - platform/platform-impl/src/com/intellij/ide/ui/customization/CustomizationActionPanelLayoutUtils.kt

//! The Customize Toolbar dialog: the actions of one toolbar as a tree, where they are added, removed and moved.

mod add_action;
mod icons;
#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, FocusHandle, Focusable, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Point, Render, SharedString, Styled as _, Subscription, Window, canvas, div, px, size,
};
use jolt_actions::ActionSystem;
use jolt_actions::customization::{Component, CustomActionsSchema, DropAt, EditedGroup, Node};
use jolt_ui::action_toolbar::{self, ActionToolbar};
use jolt_ui::button::Button;
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper};
use jolt_ui::mnemonic::Mnemonic;
use jolt_ui::popup_menu::{ActionKeystrokes, ActionShortcuts, ActionTexts, ContextMenu, MenuEntry, MenuIcon, MenuItem};
use jolt_ui::row_dragging::RowDrops;
use jolt_ui::speed_search::SpeedSearchHost as _;
use jolt_ui::toolbar_decorator::{DecoratorButton, presses};
use jolt_ui::tree::{self, CellState, Dragging, Tree, TreeDrop, TreeEvent, TreeId, TreeLayout, TreeNode, TreeRow};
use jolt_ui::{ActionButton, ActiveTheme as _, DropPlace};

use self::add_action::AddActionPanel;
use self::icons::{IconChooser, IconInfo};
use crate::customization::{Customization, action_icon};
use crate::filter_field::{FilterEvent, FilterField};
use crate::keymap::Keymaps;
use crate::text::control_text;
use crate::window_state::app_place;

/// `AllIcons.Toolbar.Unknown`, also what a toolbar shows for an action without an icon.
pub const UNKNOWN_ICON: &str = "expui/toolbar/unknown.svg";

const ADD: &str = "expui/general/add.svg";
const EDIT: &str = "expui/general/edit.svg";
const MOVE_UP: &str = "expui/general/moveUp.svg";
const MOVE_DOWN: &str = "expui/general/moveDown.svg";
const REMOVE: &str = "expui/general/delete.svg";
const RESTORE: &str = "expui/vcs/revert.svg";
const SEPARATOR: &str = "expui/general/separatorHorizontal.svg";

/// `CustomizationUtil.createCustomizeGroupDialog`'s size, title and all.
const DIALOG_SIZE: f32 = 600.;
/// `new JPanel(new BorderLayout(5, 5))`.
const GAP: f32 = 5.;
/// Between the toolbar and the filter (`setupTopPanelLayout`), and the most that the filter is wide (`setMaximumSize`).
const COLUMNS_GAP: f32 = 32.;
const FILTER_WIDTH: f32 = 300.;
/// Around the trees.
const BORDER: f32 = 1.;
/// `FilterComponent`'s `historyPropertyName` in both dialogs.
const FILTER_HISTORY_KEY: &str = "CUSTOMIZE_ACTIONS";

fn ide_message(key: &str, args: &[&str], cx: &App) -> SharedString {
    ActionTexts::message("messages.IdeBundle", key, args, cx).unwrap_or_default()
}

/// A control's text without the marker of its mnemonic.
fn plain(text: &SharedString) -> SharedString {
    jolt_ui::mnemonic::split(text.clone()).0
}

/// The actions with their texts, icons and shortcuts.
fn actions(cx: &App) -> Rc<ActionSystem> {
    cx.try_global::<Keymaps>().map(|keymaps| keymaps.active.clone()).unwrap_or_else(|| Rc::new(ActionSystem::load_bundled("$default")))
}

/// Opens the dialog for the toolbar whose group is `id` (`CustomizationUtil.createCustomizeGroupDialog`).
pub fn open(id: &'static str, name: SharedString, window: &mut Window, cx: &mut App) {
    let Some(panel) = CustomizePanel::new(id, &name, cx) else { return };
    let options = CustomizePanel::dialog(&panel, &name, cx);
    let modified = panel.clone();
    // Closed otherwise, it drops what wasn't applied.
    DialogWrapper::open(options, window, move |_, _| drop(modified), cx);
}

/// How a row of either tree looks: its icon, text and the grey text after it (`MyTreeCellRenderer`).
#[derive(Clone, Default)]
struct RowLook {
    icon: Option<SharedString>,
    text: SharedString,
    description: Option<SharedString>,
}

impl RowLook {
    /// `customizeCellRenderer`: an action or a group. Those at the top have no icon.
    fn of_action(component: &Component, depth: usize, schema: &CustomActionsSchema, system: &ActionSystem, cx: &App) -> Self {
        let id = component.action_id();
        let has_description = cx.try_global::<crate::TreePresentation>().is_some_and(|tree| tree.file_details);
        Self {
            icon: id.filter(|_| depth > 1).and_then(|id| action_icon(id, schema, system)),
            text: system.component_text(component).into(),
            description: id.filter(|_| has_description).map(|id| id.to_owned().into()),
        }
    }
}

fn row_cell(look: &RowLook, selected: bool, focused: bool, height: f32, cx: &App) -> ColoredCell {
    let theme = cx.theme();
    let color: Hsla = match selected && focused {
        true => jolt_ui::current_theme::tree::selection_foreground(theme, true),
        false => jolt_ui::current_theme::tree::foreground(theme),
    };
    let cell = ColoredCell::new(height);
    let cell = match &look.icon {
        Some(icon) => cell.icon(icon.clone()).icon_size(jolt_icons::size(icon).unwrap_or((16., 16.))),
        None => cell,
    };
    let cell = cell.append(Fragment::new(look.text.clone(), color));
    match &look.description {
        Some(text) => cell.append(Fragment::new("   ", color)).append(Fragment::new(text.clone(), jolt_ui::color_util::gray())),
        None => cell,
    }
}

/// A tree of actions, which the field above it searches (`setupFilterComponent`).
fn action_tree<T: TreeId>(look: impl Fn(&TreeRow<T>, &App) -> RowLook + 'static, cx: &mut Context<Tree<T>>) -> Tree<T> {
    let look = Rc::new(look);
    let (measured, searched) = (look.clone(), look.clone());
    let layout = TreeLayout::from_theme(cx);
    let paint = move |row: &TreeRow<T>, state: CellState, _: &mut Window, cx: &mut App| {
        tree::paint_element(row_cell(&look(row, cx), state.selected, state.focused, state.row_height, cx))
    };
    let mut tree = Tree::new(layout, paint, cx);
    tree.set_cell_width(move |row, window, cx| {
        row_cell(&measured(row, cx), false, false, TreeLayout::from_theme(cx).row_height, cx).preferred_width(window, cx)
    });
    tree.set_dynamic_search_text(move |id, cx| {
        searched(&TreeRow { id: id.clone(), depth: 0, leaf: true, expanded: false }, cx).text.to_string()
    });
    tree.set_search_expands(true);
    tree.set_searched_from_field();
    tree.set_multiple_selection(true);
    tree
}

/// The filter of a tree of actions.
fn tree_filter<T: TreeId>(tree: &Entity<Tree<T>>, cx: &mut App) -> Entity<FilterField> {
    let filter = cx.new(|cx| {
        let mut filter = FilterField::new(FILTER_HISTORY_KEY, cx);
        filter.moves_in_matches(cx);
        filter
    });
    let tree = tree.clone();
    cx.subscribe(&filter, move |filter, event: &FilterEvent, cx| {
        let text = filter.read(cx).text(cx);
        let key = match event {
            FilterEvent::Filter => None,
            FilterEvent::Move(key) => Some(*key),
        };
        tree.update(cx, |tree, cx| tree.select_match(key, &text, cx));
    })
    .detach();
    filter
}

/// A tree in a `JBScrollPane`.
fn scroll_pane(tree: impl IntoElement, cx: &App) -> gpui::Div {
    div()
        .flex_1()
        .min_h_0()
        .border(px(BORDER))
        .border_color(cx.theme().color_or("Borders.color", 0x26282C))
        .debug_selector(|| "actions".into())
        .child(tree)
}

/// `CustomizationUtil.ToolbarCustomizableActionsPanel`.
pub struct CustomizePanel {
    system: Rc<ActionSystem>,
    /// Shared with the tree's renderer.
    group: Rc<RefCell<EditedGroup>>,
    tree: Entity<Tree<u64>>,
    filter: Entity<FilterField>,
    menu: ContextMenu,
    bounds: Rc<std::cell::Cell<Bounds<Pixels>>>,
    keys: Option<Subscription>,
}

/// What the panel's buttons and menu do, each while it is enabled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Add,
    AddSeparator,
    EditIcon,
    MoveUp,
    MoveDown,
    Remove,
    RestoreLastState,
    RestoreDefaults,
}

impl Command {
    const ALL: [Self; 8] = [
        Self::Add,
        Self::AddSeparator,
        Self::EditIcon,
        Self::MoveUp,
        Self::MoveDown,
        Self::Remove,
        Self::RestoreLastState,
        Self::RestoreDefaults,
    ];

    fn key(self) -> &'static str {
        match self {
            Self::Add => "group.customizations.add.action.below",
            Self::AddSeparator => "button.add.separator",
            Self::EditIcon => "button.edit.action.icon",
            Self::MoveUp => "button.move.up",
            Self::MoveDown => "button.move.down",
            Self::Remove => "button.remove",
            Self::RestoreLastState => "button.restore.last.state",
            Self::RestoreDefaults => "button.restore.defaults",
        }
    }

    fn text(self, cx: &App) -> SharedString {
        plain(&control_text("messages.IdeBundle", self.key(), cx))
    }

    /// `registerCustomShortcutSet` on the panel.
    fn pressed_by(self, stroke: &gpui::Keystroke, cx: &App) -> bool {
        match self {
            Self::EditIcon => ActionKeystrokes::matches("EditSource", stroke, cx),
            Self::MoveUp => presses(DecoratorButton::Up, stroke, cx),
            Self::MoveDown => presses(DecoratorButton::Down, stroke, cx),
            // `KeymapUtil.filterKeyStrokes`: not Delete and Backspace alone.
            Self::Remove => stroke.modifiers.modified() && ActionKeystrokes::matches("$Delete", stroke, cx),
            _ => false,
        }
    }

    fn shortcut(self, cx: &App) -> Option<SharedString> {
        match self {
            Self::EditIcon => ActionShortcuts::text("EditSource", cx),
            Self::MoveUp => DecoratorButton::Up.shortcut(cx),
            Self::MoveDown => DecoratorButton::Down.shortcut(cx),
            Self::Remove => {
                let strokes = ActionKeystrokes::of("$Delete", cx);
                strokes.iter().find(|stroke| stroke.modifiers.modified()).map(|stroke| {
                    let held = stroke.modifiers;
                    jolt_ui::keymap_text::shortcut_text(&[(held.control, held.alt, held.shift, held.platform, &stroke.key)]).into()
                })
            }
            _ => None,
        }
    }
}

impl Focusable for CustomizePanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.tree.focus_handle(cx)
    }
}

impl CustomizePanel {
    fn new(id: &str, name: &str, cx: &mut App) -> Option<Entity<Self>> {
        let (system, saved) = (actions(cx), Customization::schema(cx));
        let group = Rc::new(RefCell::new(EditedGroup::new(id, name, &saved, &system)?));
        let panel = cx.new(|cx| Self::with_group(group, system, cx));
        panel.update(cx, |this, cx| this.show_group(None, cx));
        Some(panel)
    }

    fn with_group(group: Rc<RefCell<EditedGroup>>, system: Rc<ActionSystem>, cx: &mut Context<Self>) -> Self {
        let (shown, actions) = (group.clone(), system.clone());
        let look = move |row: &TreeRow<u64>, cx: &App| {
            let group = shown.borrow();
            let Some(node) = group.node(row.id) else { return RowLook::default() };
            RowLook::of_action(&node.component, row.depth, group.schema(), &actions, cx)
        };
        let (into, dropped) = (group.clone(), group.clone());
        let drops = RowDrops::new(
            move |_: &u64, &other: &u64, _: &App| into.borrow().node(other).is_some_and(Node::is_group),
            move |&row: &u64, &other: &u64, place, _: &App| dropped.borrow().can_drop(row, other, drop_at(place)),
        );
        let tree = cx.new(|cx| {
            let mut tree = action_tree(look, cx);
            tree.set_dragging(Dragging::rows(drops));
            tree
        });
        cx.subscribe(&tree, |_, _, _: &TreeEvent<u64>, cx| cx.notify()).detach();
        cx.subscribe(&tree, |this, _, drop: &TreeDrop<u64>, cx| {
            let Some(&dragged) = drop.sources.first() else { return };
            this.group.borrow_mut().drop(dragged, drop.target, drop_at(drop.place));
            this.show_group(Some(vec![dragged]), cx);
        })
        .detach();
        let filter = tree_filter(&tree, cx);
        Self { system, group, tree, filter, menu: ContextMenu::default(), bounds: Rc::default(), keys: None }
    }

    fn dialog(panel: &Entity<Self>, name: &str, cx: &mut App) -> DialogOptions {
        let (modified, applied) = (panel.clone(), panel.clone());
        let buttons = vec![
            DialogButton::new("Cancel"),
            DialogButton::new(ide_message("dialog.apply", &[], cx)).enabled_when(move |cx| modified.read(cx).is_modified(cx)),
            DialogButton::default("OK"),
        ];
        let before_close = move |result: DialogResult, _: &mut Window, cx: &mut App| match result {
            DialogResult::Button(1) => {
                applied.update(cx, |this, cx| this.apply(cx));
                false
            }
            DialogResult::Button(2) => {
                applied.update(cx, |this, cx| this.apply(cx));
                true
            }
            _ => true,
        };
        // `BorderLayout.minimumLayoutSize`: the filter's row, whose toolbar and field can be hidden, over the tree's scroll pane.
        let (width, height) = jolt_ui::scrollbar::scroll_pane_minimum_size(BORDER, false);
        let least = size(width, action_toolbar::height(cx.theme()) + GAP + height);
        DialogOptions {
            buttons,
            initial_size: Some(size(DIALOG_SIZE, DIALOG_SIZE)),
            focus: Some(panel.focus_handle(cx)),
            before_close: Some(Rc::new(before_close)),
            ..DialogOptions::new(ide_message("dialog.title.customize.0", &[name], cx), panel.clone(), least)
        }
    }

    /// Whether the changes aren't those that are saved.
    fn is_modified(&self, cx: &App) -> bool {
        *self.group.borrow().schema() != *Customization::schema(cx)
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let schema = self.group.borrow_mut().optimize(&self.system);
        if schema != *Customization::schema(cx) {
            Customization::set(schema, cx);
        }
        cx.notify();
    }

    /// Shows the group as it is now, with the same nodes expanded and `selected` ones selected.
    /// Without any it is new: everything is expanded, and what was selected is, by the actions, else the first row.
    fn show_group(&mut self, selected: Option<Vec<u64>>, cx: &mut Context<Self>) {
        fn tree_node(node: &Node) -> TreeNode<u64> {
            match node.children.is_empty() {
                true => TreeNode::leaf(node.key),
                false => TreeNode::branch(node.key, node.children.iter().map(tree_node).collect()),
            }
        }
        let root = tree_node(self.group.borrow().root());
        self.tree.update(cx, |tree, cx| {
            tree.set_roots(vec![root], cx);
            match selected {
                Some(selected) => {
                    if let [id] = selected.as_slice() {
                        tree.select_path(*id, cx);
                    } else {
                        tree.select_many(selected, cx);
                    }
                }
                None => {
                    tree.expand_all(cx);
                    let first = tree.rows().first().map(|row| row.id);
                    tree.select(first, cx);
                }
            }
        });
        cx.notify();
    }

    /// The rows selected, from the top down.
    fn selection(&self, cx: &App) -> Vec<u64> {
        let tree = self.tree.read(cx);
        tree.rows().iter().map(|row| row.id).filter(|id| tree.selection().contains(&id)).collect()
    }

    /// The row that an action for one is about, if just one is selected.
    fn single(&self, cx: &App) -> Option<u64> {
        match self.selection(cx).as_slice() {
            [id] => Some(*id),
            _ => None,
        }
    }

    /// `TreeSelectionAction.update` and those after it.
    fn is_enabled(&self, command: Command, cx: &App) -> bool {
        let (group, selection) = (self.group.borrow(), self.selection(cx));
        let single = self.single(cx);
        match command {
            Command::Add => single.is_some_and(|id| group.can_add_at(id)),
            Command::AddSeparator => single.is_some_and(|id| group.can_change(&[id])),
            Command::EditIcon => {
                let lead = self.tree.read(cx).selected().copied().and_then(|id| group.node(id));
                let id = lead.and_then(|node| node.component.action_id());
                group.can_change(&selection) && id.is_some_and(|id| self.system.registry.get(id).is_some())
            }
            Command::MoveUp => group.can_move(&selection, false),
            Command::MoveDown => group.can_move(&selection, true),
            Command::Remove => group.can_change(&selection),
            Command::RestoreLastState => self.is_modified(cx),
            Command::RestoreDefaults => *group.schema() != group.defaults(&Customization::schema(cx)),
        }
    }

    fn perform(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_enabled(command, cx) {
            return;
        }
        match command {
            Command::Add => self.ask_for_actions(window, cx),
            Command::AddSeparator => {
                let added = self.single(cx).and_then(|id| self.group.borrow_mut().add_separator(id));
                self.show_group(Some(added.into_iter().collect()), cx);
            }
            Command::EditIcon => self.ask_for_icon(window, cx),
            Command::MoveUp | Command::MoveDown => {
                let selection = self.selection(cx);
                self.group.borrow_mut().move_by_one(&selection, command == Command::MoveDown);
                self.show_group(Some(selection), cx);
            }
            Command::Remove => {
                let selection = self.selection(cx);
                self.group.borrow_mut().remove(&selection);
                self.show_group(Some(Vec::new()), cx);
            }
            Command::RestoreLastState => self.reset(false, cx),
            Command::RestoreDefaults => self.reset(true, cx),
        }
    }

    /// `reset`: the saved changes, or none, with the same actions selected.
    fn reset(&mut self, to_defaults: bool, cx: &mut Context<Self>) {
        let id_of = |group: &EditedGroup, key: u64| group.node(key).and_then(|node| node.component.action_id().map(str::to_owned));
        let selected: Vec<_> = self.selection(cx).into_iter().map(|key| id_of(&self.group.borrow(), key)).collect();
        self.group.borrow_mut().reset(&Customization::schema(cx), to_defaults, &self.system);
        self.show_group(None, cx);
        let group = self.group.borrow();
        let find = |id: &Option<String>| {
            let rows = self.tree.read(cx).rows();
            rows.iter().map(|row| row.id).find(|key| id.is_some() && id_of(&group, *key) == *id)
        };
        let again: HashSet<u64> = selected.iter().filter_map(find).collect();
        drop(group);
        if !again.is_empty() {
            self.tree.update(cx, |tree, cx| tree.select_many(again.into_iter().collect(), cx));
        }
    }

    /// `AddActionActionBase.actionPerformed`.
    fn ask_for_actions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.single(cx) else { return };
        let schema = self.group.borrow().schema().clone();
        let this = cx.weak_entity();
        let added = move |components: Vec<Component>, icon: Option<IconInfo>, cx: &mut App| {
            this.update(cx, |this, cx| {
                if let ([component], Some(icon)) = (components.as_slice(), icon)
                    && let Some(id) = component.action_id()
                {
                    this.set_icon(id, &icon);
                }
                if components.is_empty() {
                    return;
                }
                let is_group = this.group.borrow().node(at).is_some_and(Node::is_group);
                let last = this.group.borrow_mut().add(at, components, &this.system);
                if is_group {
                    this.tree.update(cx, |tree, cx| tree.set_expanded(at, true, cx));
                }
                this.show_group(Some(last.into_iter().collect()), cx);
            })
            .ok();
        };
        AddActionPanel::open(schema, self.system.clone(), added, window, cx);
    }

    /// `EditIconAction.actionPerformed`.
    fn ask_for_icon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let lead = self.tree.read(cx).selected().copied();
        let id = lead.and_then(|key| self.group.borrow().node(key).and_then(|node| node.component.action_id().map(str::to_owned)));
        let Some(id) = id else { return };
        let schema = self.group.borrow().schema().clone();
        let chooser = cx.new(|cx| IconChooser::new(&schema, self.system.clone(), cx));
        chooser.update(cx, |chooser, cx| chooser.select_for(Some(&id), &schema, cx));
        let content = cx.new(|_| IconDialog { chooser: chooser.clone() });
        let width = chooser.read(cx).combo().read(cx).preferred_width(window, cx);
        let options = DialogOptions {
            buttons: vec![DialogButton::new("Cancel"), DialogButton::default("OK")],
            focus: Some(chooser.focus_handle(cx)),
            place: Some(app_place("com.intellij.ide.ui.customization.CustomizableActionsPanel$EditIconDialog", window, cx)),
            ..DialogOptions::new(ide_message("title.choose.action.icon", &[], cx), content, size(width, jolt_ui::combo_box::height(cx)))
        };
        let this = cx.weak_entity();
        let done = move |result: DialogResult, cx: &mut App| {
            let icon = chooser.read(cx).selected(cx).cloned();
            if let (DialogResult::Button(1), Some(icon)) = (result, icon) {
                this.update(cx, |this, cx| {
                    this.set_icon(&id, &icon);
                    cx.notify();
                    this.tree.update(cx, |_, cx| cx.notify());
                })
                .ok();
            }
        };
        DialogWrapper::open(options, window, done, cx);
    }

    /// `setCustomIcon`: an action's own icon is no change of it, and a file without an icon changes nothing.
    fn set_icon(&mut self, id: &str, icon: &IconInfo) {
        let mut group = self.group.borrow_mut();
        if action_icon(id, group.schema(), &self.system).as_ref() == Some(&icon.icon) {
            return;
        }
        let Some(shown) = crate::customization::icon_by_reference(&icon.reference, &self.system) else { return };
        let is_own = crate::customization::own_icon(id, &self.system) == Some(shown.as_ref());
        group.set_icon(id, (!is_own).then(|| icon.reference.to_string()));
    }

    fn menu_item(&self, command: Command, icon: Option<&'static str>, cx: &App) -> MenuEntry {
        let on_group = self.single(cx).and_then(|id| self.group.borrow().node(id).map(Node::is_group)).unwrap_or_default();
        let key = if command == Command::Add && on_group { "group.customizations.add.action.group" } else { command.key() };
        let (text, mnemonic) = jolt_ui::mnemonic::split(control_text("messages.IdeBundle", key, cx));
        let mut item = MenuItem::new(format!("{command:?}"), text.clone());
        item.mnemonic = mnemonic.map(|index| Mnemonic::new(text, index));
        item.shortcut = command.shortcut(cx);
        item.icon = icon.map_or(MenuIcon::None, |icon| MenuIcon::Path(icon.into()));
        item.enabled = self.is_enabled(command, cx);
        MenuEntry::Item(item)
    }

    /// `createPopupActionGroup`.
    fn show_menu(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let entries = vec![
            self.menu_item(Command::EditIcon, Some(EDIT), cx),
            self.menu_item(Command::Remove, Some(REMOVE), cx),
            MenuEntry::Separator,
            self.menu_item(Command::Add, Some(ADD), cx),
            self.menu_item(Command::AddSeparator, Some(SEPARATOR), cx),
        ];
        ContextMenu::show(self, |this| &mut this.menu, entries, position, Self::choose, window, cx);
    }

    /// `getRestoreGroup`'s popup, under its button.
    fn show_restore_popup(&mut self, button: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let entries = vec![self.menu_item(Command::RestoreLastState, None, cx), self.menu_item(Command::RestoreDefaults, None, cx)];
        let entries = jolt_ui::list_popup::from_menu(entries);
        ContextMenu::show_list(self, |this| &mut this.menu, None, entries, button.bottom_left(), Self::choose, window, cx);
    }

    fn choose(&mut self, id: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(command) = Command::ALL.into_iter().find(|command| format!("{command:?}") == id.as_ref()) {
            self.perform(command, window, cx);
        }
    }

    fn follow_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.subscribe_in(&self.tree.clone(), window, |this, _, event: &TreeEvent<u64>, window, cx| {
            if let TreeEvent::ContextMenu { position, .. } = event {
                this.show_menu(*position, window, cx);
            }
        })
        .detach();
        let (this, own) = (cx.weak_entity(), window.window_handle());
        self.keys = Some(cx.intercept_keystrokes(move |event, window, cx| {
            let command = Command::ALL.into_iter().find(|command| command.pressed_by(&event.keystroke, cx));
            let (Some(command), Some(this)) = (command, this.upgrade()) else { return };
            if window.window_handle() != own || this.read(cx).menu.is_open() || !this.read(cx).is_enabled(command, cx) {
                return;
            }
            cx.stop_propagation();
            this.update(cx, |this, cx| this.perform(command, window, cx));
        }));
    }

    fn render_top(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let height = jolt_ui::form::field_height(cx);
        let add_text = plain(&control_text("messages.IdeBundle", "group.customizations.add.action.button", cx));
        let add_width = Button::width(&add_text, window, cx);
        let add = Button::new("customize-add", add_text)
            .laid_out_height(height)
            .enabled(self.is_enabled(Command::Add, cx))
            .on_click(cx.listener(|this, _, window, cx| this.perform(Command::Add, window, cx)));
        let button = |command: Command, icon: &'static str, cx: &mut Context<Self>| {
            let help = jolt_ui::help_tooltip::HelpTooltip::new(command.text(cx)).shortcut(command.shortcut(cx));
            ActionButton::new(command.key(), icon)
                .help(help)
                .disabled(!self.is_enabled(command, cx))
                .on_click(cx.listener(move |this, _, window, cx| this.perform(command, window, cx)))
        };
        let restore = {
            let this = cx.weak_entity();
            let can_restore = self.is_enabled(Command::RestoreLastState, cx) || self.is_enabled(Command::RestoreDefaults, cx);
            ActionButton::new("customize-restore", RESTORE)
                .tooltip(ide_message("group.customizations.restore.action.group", &[], cx))
                .dropdown(true)
                .live(self.menu.is_open(), cx)
                .disabled(!can_restore)
                .on_click_bounds(move |bounds, window, cx| {
                    this.update(cx, |this, cx| this.show_restore_popup(*bounds, window, cx)).ok();
                })
        };
        let toolbar = ActionToolbar::new("customize-toolbar")
            .button(button(Command::EditIcon, EDIT, cx))
            .button(button(Command::MoveUp, MOVE_UP, cx))
            .button(button(Command::MoveDown, MOVE_DOWN, cx))
            .separator()
            .button(button(Command::Remove, REMOVE, cx))
            .button(restore);
        let toolbar_width = toolbar.preferred_width(cx.theme());
        let room = f32::from(self.bounds.get().size.width) - add_width - toolbar_width - COLUMNS_GAP;
        self.filter.update(cx, |filter, cx| filter.set_width(room.clamp(0., FILTER_WIDTH), cx));
        div()
            .flex_none()
            .w_full()
            .h(px(height.max(action_toolbar::height(cx.theme()))))
            .flex()
            .items_center()
            .child(div().flex_none().w(px(add_width)).child(add))
            .child(div().flex_none().w(px(toolbar_width)).child(toolbar))
            .child(div().flex_1())
            .child(self.filter.clone())
            .into_any_element()
    }
}

fn drop_at(place: DropPlace) -> DropAt {
    match place {
        DropPlace::On => DropAt::Into,
        DropPlace::Above => DropAt::Above,
        DropPlace::Below => DropAt::Below,
    }
}

impl Render for CustomizePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.keys.is_none() {
            self.follow_keys(window, cx);
        }
        let (bounds, this) = (self.bounds.clone(), cx.weak_entity());
        let measure = canvas(
            move |area, _, cx| {
                // The filter's width comes from the panel's.
                if bounds.replace(area).size != area.size {
                    cx.defer(move |cx| _ = this.update(cx, |_, cx| cx.notify()));
                }
            },
            |_, _, _, _| {},
        );
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(GAP))
            .child(self.render_top(window, cx))
            .child(scroll_pane(self.tree.clone(), cx))
            .child(measure.absolute().top_0().left_0().size_full())
            .children(self.menu.render(window))
    }
}

/// The content of `EditIconDialog`: its box at the top.
struct IconDialog {
    chooser: Entity<IconChooser>,
}

impl Render for IconDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.chooser.clone()).text_color(cx.theme().color_or("Label.foreground", 0xD1D3D9))
    }
}
