//! The groups in the list: their lines, what their menus do, and naming one in its line.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Entity, Focusable as _, IntoElement as _, ParentElement as _, Pixels, Point, SharedString, Styled as _,
    Subscription, Window, div,
};
use jolt_ui::ActiveTheme as _;
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::current_theme::window as window_theme;
use jolt_ui::icons::{general, nodes};
use jolt_ui::popup_menu::{ActionTexts, ContextMenu, MenuEntry, MenuIcon, MenuItem};
use jolt_ui::tree::{CellState, Tree, TreeNode};
use jolt_ui::{ActionButton, DropPlace};
use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf};

use super::lines::{buttons, line, line_end, line_icon};
use super::listing::Item;
use super::places::Move;
use super::{PIN, ProjectSidebar, Shown, SidebarState, set_state, state};
use crate::groups::{Group, GroupId, Groups};
use crate::projects_window;
use crate::worktree_operations::counted;

pub(crate) const NEW_GROUP_TEXT: &str = "New Group";
pub(crate) const OPEN_ALL_TEXT: &str = "Open All";
pub(crate) const CLOSE_ALL_TEXT: &str = "Close All";
/// In the menu of a project: a group's number follows, or one of the others.
const GROUP: &str = "group:";
const NEW: &str = "new";
const NONE: &str = "none";

/// A group is being named.
pub(super) struct Naming {
    /// The focus goes back to where it was before.
    returns: bool,
    /// A click elsewhere ends it.
    _left: Subscription,
}

impl ProjectSidebar {
    /// Changes the groups. The projects that `change` gives are pinned from then on, and those that are in a group no longer.
    fn change_groups(&mut self, change: impl FnOnce(&mut Groups) -> Vec<MachinePathBuf>, cx: &mut Context<Self>) {
        let mut groups = self.groups.clone();
        let out = change(&mut groups);
        groups.store();
        for root in crate::pinned::pinned().iter().filter(|root| groups.of(root).is_some()) {
            crate::pinned::set_pinned(root, false);
        }
        out.iter().for_each(|root| crate::pinned::set_pinned(root, true));
        self.update(cx);
        projects_window::arrange(cx);
    }

    /// The group that a project is in, with those that this is in.
    pub(super) fn group_path(&self, root: &MachinePath) -> Option<String> {
        self.groups.of(root).map(|group| self.groups.path(group.id))
    }

    pub(super) fn is_grouped(&self, root: &MachinePath) -> bool {
        self.groups.of(root).is_some()
    }

    /// The lines that the one of `item` is in, below this computer's own.
    pub(super) fn above(&self, item: &Item) -> Vec<Item> {
        let main = match item {
            Item::Project(root) | Item::MoreWorktrees(root) => Some(root.as_path()),
            Item::Worktree(root) => self.main_of_worktree(root),
            _ => None,
        };
        let group = match item {
            Item::Group(id) => self.groups.get(*id).and_then(|group| group.into),
            _ => main.and_then(|main| self.groups.of(main)).map(|group| group.id),
        };
        let groups = self.groups.down_to(group).into_iter().map(|group| Item::Group(group.id));
        let main = main.filter(|_| !matches!(item, Item::Project(_))).map(|main| Item::Project(main.to_owned()));
        groups.chain(main).collect()
    }

    /// The groups and projects in a group.
    pub(super) fn lines_in(&self, group: &Group) -> Vec<Item> {
        let groups = self.groups.inside(Some(group.id)).map(|group| Item::Group(group.id));
        groups.chain(group.projects.iter().cloned().map(Item::Project)).collect()
    }

    pub(super) fn group_node(&self, id: GroupId) -> TreeNode<Item> {
        let lines = self.groups.get(id).map(|group| self.lines_in(group)).unwrap_or_default();
        if lines.is_empty() {
            return TreeNode::leaf(Item::Group(id));
        }
        TreeNode::branch(Item::Group(id), lines.into_iter().map(|line| self.node(line)).collect())
    }

    /// Whether anything in a group is open. An empty one looks as if so.
    pub(super) fn is_group_active(&self, id: GroupId) -> bool {
        let projects = self.groups.projects(Some(id));
        projects.is_empty() || projects.iter().any(|root| self.is_active(root))
    }

    /// Expands a group or collapses it, in both lists.
    pub(super) fn set_group_expanded(&mut self, id: GroupId, expanded: bool, cx: &mut Context<Self>) {
        self.set_collapsed(id, !expanded, cx);
        self.tree.update(cx, |tree, cx| tree.set_expanded(Item::Group(id), expanded, cx));
        if expanded {
            self.expand_stored(cx);
        }
    }

    /// What Right and Left do in the folded list, as in a tree: a group expands or collapses. From what is in one, or is collapsed
    /// already, Left goes to the group that it is in.
    pub(super) fn expand_cell(&mut self, item: &Item, expands: bool, cx: &mut Context<Self>) {
        match item {
            Item::Group(id) if self.has_lines(*id) && self.is_group_open(*id) != expands => self.set_group_expanded(*id, expands, cx),
            _ if expands => {}
            _ => {
                let group = self.above(item).into_iter().rfind(|line| matches!(line, Item::Group(_)));
                group.into_iter().for_each(|group| self.go_to(group, cx));
            }
        }
    }

    /// Whether something is in a group.
    fn has_lines(&self, id: GroupId) -> bool {
        self.groups.get(id).is_some_and(|group| !self.lines_in(group).is_empty())
    }

    /// Whether what is in a group shows in the folded list, below the group's head.
    pub(super) fn is_group_open(&self, id: GroupId) -> bool {
        self.has_lines(id) && self.groups.get(id).is_some_and(|group| !group.collapsed)
    }

    /// The names of a group and of those that it is in, the outermost first. None if there is no such group.
    pub(crate) fn group_names(&self, id: GroupId) -> Vec<SharedString> {
        self.groups.down_to(Some(id)).into_iter().map(|group| group.name.clone().into()).collect()
    }

    /// The projects in a group that aren't open.
    pub(crate) fn closed_in(&self, id: GroupId) -> Vec<MachinePathBuf> {
        self.groups.projects(Some(id)).into_iter().filter(|root| self.row(root).is_none()).collect()
    }

    /// The projects in a group that are open, and their worktrees.
    pub(crate) fn open_in(&self, id: GroupId) -> Vec<MachinePathBuf> {
        let projects = self.groups.projects(Some(id));
        self.rows.iter().filter(|row| projects.contains(row.owner())).map(|row| row.root.clone()).collect()
    }

    pub(super) fn set_collapsed(&mut self, id: GroupId, collapsed: bool, cx: &mut Context<Self>) {
        if self.groups.get(id).is_some_and(|group| group.collapsed != collapsed) {
            self.groups.set_collapsed(id, collapsed);
            self.groups.store();
            self.relist(cx);
        }
    }

    /// Makes a group in `into`, or in none, with the project in it, and has the user name it.
    pub(crate) fn new_group(
        &mut self,
        project: Option<MachinePathBuf>,
        into: Option<GroupId>,
        machine: &Machine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut groups = self.groups.clone();
        let id = groups.add(into, machine);
        if let Some(root) = project {
            groups.put(&root, id, None);
        }
        let made = |known: &mut Groups| {
            *known = groups;
            Vec::new()
        };
        self.change_groups(made, cx);
        self.name_group(id, window, cx);
    }

    /// Has the user name a group in its line, which shows then.
    fn name_group(&mut self, id: GroupId, window: &mut Window, cx: &mut Context<Self>) {
        self.end_search(cx);
        if state(cx) != Some(SidebarState::Open) {
            set_state(Some(SidebarState::Open), cx);
        }
        let returns = !self.has_focus(window, cx);
        self.remember_focus(window, cx);
        let place = Item::Place(self.machine_of(&Item::Group(id)));
        for line in std::iter::once(place).chain(self.above(&Item::Group(id))) {
            if let Item::Group(id) = line {
                self.set_collapsed(id, false, cx);
            }
            self.tree.update(cx, |tree, cx| tree.set_expanded(line, true, cx));
        }
        self.returns_after_naming = self.tree.update(cx, |tree, cx| tree.start_editing(&Item::Group(id), window, cx)) && returns;
    }

    /// The tree has changed: a group may be named in it now, or no longer.
    pub(super) fn watch_naming(&mut self, tree: Entity<Tree<Item>>, window: &mut Window, cx: &mut Context<Self>) {
        let field = tree.read(cx).editing_field().map(|field| field.focus_handle(cx));
        match (field, &self.naming) {
            (Some(field), None) => {
                let left = cx.on_focus_out(&field, window, |this, _, _, cx| this.tree.update(cx, |tree, cx| tree.stop_editing(cx)));
                self.naming = Some(Naming { returns: std::mem::take(&mut self.returns_after_naming), _left: left });
            }
            (None, Some(_)) => {
                let returns = self.naming.take().is_some_and(|naming| naming.returns);
                // Once the tree has the focus, unless something else took it.
                cx.defer_in(window, move |this, window, cx| {
                    if returns && this.focus.is_focused(window) {
                        this.leave(window, cx);
                    }
                });
            }
            _ => {}
        }
    }

    /// `EditProjectGroupAction`: an empty name leaves the group the one it has, and so does that of another group beside it.
    pub(super) fn rename_group(&mut self, id: GroupId, name: &str, cx: &mut Context<Self>) {
        let name = name.trim();
        if name.is_empty() || self.groups.get(id).is_none_or(|group| group.name == name) {
            return;
        }
        if !self.groups.is_taken(name, id) {
            let renamed = |groups: &mut Groups| {
                groups.rename(id, name);
                Vec::new()
            };
            return self.change_groups(renamed, cx);
        }
        let text = |key: &str, args: &[&str], cx: &App| ActionTexts::message("messages.IdeBundle", key, args, cx).unwrap_or_default();
        let options = AlertOptions {
            title: text("dialog.title.change.group.name", &[], cx),
            message: text("error.group.already.exists", &[name], cx),
            options: vec!["OK".into()],
            default: 0,
            icon: AlertIcon::Error,
            do_not_ask: None,
            help: None,
        };
        projects_window::with_window(cx, move |_, window, cx| AlertDialog::show(options, window, |_, _| {}, cx));
    }

    /// Deletes a group, after a question if that has projects.
    pub(crate) fn delete_group(&mut self, id: GroupId, cx: &mut Context<Self>) {
        let count = self.groups.projects(Some(id)).len();
        let deleted = move |this: &mut Self, cx: &mut Context<Self>| {
            let (around, machine) = (this.groups.get(id).and_then(|group| group.into), this.machine_of(&Item::Group(id)));
            this.change_groups(|groups| groups.delete(id), cx);
            // Its page would show nothing.
            if this.shown == Shown::Group(id) {
                match around {
                    Some(around) => projects_window::show_group(around, cx),
                    None => projects_window::show_home(machine, cx),
                }
            }
        };
        if count == 0 {
            return deleted(self, cx);
        }
        let name = self.groups.path(id);
        let stay = if count == 1 { "stays" } else { "stay" };
        let options = AlertOptions {
            title: "Delete Group".into(),
            message: format!("Delete group \u{2018}{name}\u{2019}? Its {} {stay} in the list.", counted(count, "project")).into(),
            options: vec!["Delete Group".into(), "&Cancel".into()],
            default: 0,
            icon: AlertIcon::Question,
            do_not_ask: None,
            help: None,
        };
        let list = cx.weak_entity();
        let answered = move |choice: Option<usize>, cx: &mut App| {
            if choice == Some(0) {
                list.update(cx, deleted).ok();
            }
        };
        projects_window::with_window(cx, move |_, window, cx| {
            if !jolt_ui::dialog::has_modal(cx) {
                AlertDialog::show(options, window, answered, cx);
            }
        });
    }

    /// Something was dropped on a line, or beside it.
    pub(super) fn dropped(&mut self, moved: &Item, other: &Item, place: DropPlace, cx: &mut Context<Self>) {
        let change = self.places.borrow().dropped(moved, other, place);
        change.into_iter().for_each(|change| self.move_to(change, cx));
    }

    pub(super) fn move_to(&mut self, change: Move, cx: &mut Context<Self>) {
        match change {
            Move::Group { id, into, beside } => {
                let moved = |groups: &mut Groups| {
                    groups.move_group(id, into, beside);
                    Vec::new()
                };
                self.change_groups(moved, cx);
            }
            Move::IntoGroup { root, into, beside } => {
                let moved = |groups: &mut Groups| {
                    groups.put(&root, into, beside.as_ref().map(|(other, below)| (other.as_path(), *below)));
                    Vec::new()
                };
                self.change_groups(moved, cx);
            }
            Move::Beside { root, other, below } => {
                if self.is_grouped(&root) {
                    let is_pinned = self.is_pinned(&other);
                    self.change_groups(|groups| if groups.take_out(&root) && is_pinned { vec![root.clone()] } else { Vec::new() }, cx);
                }
                projects_window::move_project(root, other, below, cx);
            }
            // It stays in the list.
            Move::Out(root) => self.change_groups(|groups| if groups.take_out(&root) { vec![root] } else { Vec::new() }, cx),
        }
    }

    /// What says where a project is in the list: whether it is pinned, for one in no group, and the group.
    pub(super) fn place_entries(&self, root: &MachinePath) -> Vec<MenuEntry> {
        let group = self.groups.of(root).map(|group| group.id);
        let pin = group.is_none().then(|| MenuEntry::Item(MenuItem::new(PIN, self.pin_text(root))));
        let to = |of: &Group| {
            let icon = MenuIcon::toggle(group == Some(of.id));
            MenuEntry::Item(MenuItem { icon, ..MenuItem::new(format!("{GROUP}{}", of.id), self.groups.path(of.id)) })
        };
        let mut groups: Vec<_> = {
            let machine = root.machine();
            self.groups.in_order().into_iter().filter(|of| of.machine == machine).map(to).collect()
        };
        groups.extend((!groups.is_empty()).then_some(MenuEntry::Separator));
        groups.push(MenuEntry::Item(MenuItem::new(format!("{GROUP}{NEW}"), NEW_GROUP_TEXT)));
        groups.extend(group.map(|_| MenuEntry::Item(MenuItem::new(format!("{GROUP}{NONE}"), "Remove from Group"))));
        // ActionsBundle.properties: `group.WelcomeScreen.MoveToGroup.text`.
        let into = MenuItem { submenu: Some(groups), ..MenuItem::new("group", "Move to Group") };
        pin.into_iter().chain([MenuEntry::Item(into)]).collect()
    }

    /// Does what one of [`Self::place_entries`] says.
    pub(super) fn place_chosen(&mut self, root: &MachinePath, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if id == PIN {
            return self.toggle_pinned(root, cx);
        }
        match id.strip_prefix(GROUP) {
            Some(NEW) => self.new_group(Some(root.to_owned()), None, &root.machine(), window, cx),
            Some(NONE) => self.move_to(Move::Out(root.to_owned()), cx),
            Some(group) => {
                let into = GroupId::parse(group).filter(|into| self.groups.of(root).is_none_or(|group| group.id != *into));
                into.into_iter().for_each(|into| self.move_to(Move::IntoGroup { root: root.to_owned(), into, beside: None }, cx));
            }
            None => {}
        }
    }

    pub(super) fn show_group_menu(&mut self, id: GroupId, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let item = |id: &'static str, text: &'static str, enabled: bool| {
            let mut item = MenuItem::new(id, text);
            item.set_enabled(enabled);
            MenuEntry::Item(item)
        };
        // A collapsed group has no arrow in the folded list.
        let toggle = (state(cx) == Some(SidebarState::Folded) && self.has_lines(id)).then(|| match self.is_group_open(id) {
            true => item("collapse", "Collapse", true),
            false => item("expand", "Expand", true),
        });
        let mut entries: Vec<_> = toggle.into_iter().flat_map(|toggle| [toggle, MenuEntry::Separator]).collect();
        entries.extend([
            item("open", OPEN_ALL_TEXT, !self.closed_in(id).is_empty()),
            item("close", CLOSE_ALL_TEXT, !self.open_in(id).is_empty()),
            MenuEntry::Separator,
            item("new", NEW_GROUP_TEXT, true),
            item("rename", "Rename", true),
            item("delete", "Delete Group", true),
        ]);
        let chosen = move |this: &mut Self, chosen: SharedString, window: &mut Window, cx: &mut Context<Self>| match chosen.as_ref() {
            "expand" | "collapse" => this.set_group_expanded(id, chosen == "expand", cx),
            "open" => projects_window::open_waiting(this.closed_in(id), cx),
            "close" => projects_window::close_projects(this.open_in(id), cx),
            "new" => this.new_group(None, Some(id), &this.machine_of(&Item::Group(id)), window, cx),
            "rename" => this.name_group(id, window, cx),
            "delete" => this.delete_group(id, cx),
            _ => {}
        };
        ContextMenu::show(self, |this| &mut this.menu, entries, position, chosen, window, cx);
    }

    /// A group, its name muted while nothing in it is open and something else shows. A collapsed one has the number of the projects in it at its end.
    pub(super) fn render_group(list: &Entity<Self>, id: GroupId, state: &CellState, cx: &App) -> Option<AnyElement> {
        let this = list.read(cx);
        let group = this.groups.get(id)?;
        let muted = window_theme::info_foreground(cx.theme());
        let name = div().flex_1().min_w_0().truncate().child(SharedString::from(&group.name));
        let name = name.when(!this.is_group_active(id) && this.shown != Shown::Group(id), |name| name.text_color(muted));
        let count = this.groups.projects(Some(id)).len();
        let end = if state.hovered {
            Some(buttons([Self::group_button(list, id, state.index)]))
        } else {
            (count > 0 && !state.expanded).then(|| line_end(count.to_string(), muted))
        };
        Some(line(state, [line_icon(nodes::FOLDER), name.into_any_element()].into_iter().chain(end)).into_any_element())
    }

    /// Shows a group's menu.
    pub(super) fn group_button(list: &Entity<Self>, id: GroupId, index: usize) -> ActionButton {
        let list = list.downgrade();
        let more = ActionButton::new(("group-more", index), general::MORE_VERTICAL).tooltip("Options");
        more.on_click(move |event, window, cx| {
            list.update(cx, |list, cx| list.show_line_menu(&Item::Group(id), event.position(), window, cx)).ok();
        })
    }
}
