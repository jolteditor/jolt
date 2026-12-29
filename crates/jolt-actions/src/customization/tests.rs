use super::*;
use crate::DEFAULT_KEYMAP;

const TOOLBAR: &str = "MainToolbarNewUI";
const NAME: &str = "Main Toolbar";

fn outline(node: &Node) -> String {
    let text = match &node.component {
        Component::Separator => "-".to_owned(),
        Component::Action(id) => id.clone(),
        Component::Group { name, popup, .. } => format!("{name}{}", if *popup { "*" } else { "" }),
    };
    if node.children.is_empty() {
        return text;
    }
    format!("{text}[{}]", node.children.iter().map(outline).collect::<Vec<_>>().join(" "))
}

fn key(node: &Node, id: &str) -> Option<u64> {
    let own = match &node.component {
        Component::Separator => "-",
        Component::Action(id) => id,
        Component::Group { name, .. } => name,
    };
    if own == id { Some(node.key) } else { node.children.iter().find_map(|child| key(child, id)) }
}

struct Tried {
    system: ActionSystem,
    edited: EditedGroup,
    saved: CustomActionsSchema,
}

impl Tried {
    fn new() -> Self {
        let system = ActionSystem::load_bundled(DEFAULT_KEYMAP);
        let saved = CustomActionsSchema::default();
        Self { edited: EditedGroup::new(TOOLBAR, NAME, &saved, &system).expect("the toolbar"), system, saved }
    }

    fn key(&self, id: &str) -> u64 {
        key(self.edited.root(), id).unwrap_or_else(|| panic!("no {id}"))
    }

    fn group(&self, name: &str) -> String {
        outline(self.edited.node(self.key(name)).expect("the group"))
    }

    fn action(id: &str) -> Component {
        Component::Action(id.to_owned())
    }

    /// Saves, and looks at what it is when it is read again.
    fn applied(&mut self) {
        let shown = outline(self.edited.root());
        self.saved = self.edited.optimize(&self.system);
        assert_eq!(self.edited.schema(), &self.saved);
        let again = EditedGroup::new(TOOLBAR, NAME, &self.saved, &self.system).expect("the toolbar");
        assert_eq!(outline(again.root()), shown);
        assert!(self.saved.actions().iter().all(|url| !matches!(url.change, Change::Moved(_))));
    }
}

#[test]
fn shows_the_groups_of_the_toolbar() {
    let tried = Tried::new();
    assert_eq!(
        tried.group("Left"),
        "Left[main.toolbar.Project VCS Group[main.toolbar.git.Branches main.toolbar.git.MergeRebase] General Actions[-]]"
    );
    assert_eq!(
        tried.group("Right"),
        "Right[ExecutionTargetsToolbarGroup[ExecutionTargets] NewUiRunWidget SearchEverywhere IDE and Project Settings]"
    );
}

#[test]
fn a_change_and_its_opposite_are_none() {
    let mut tried = Tried::new();
    let search = tried.key("SearchEverywhere");
    assert!(tried.edited.can_move(&[search], true) && tried.edited.can_move(&[search], false));
    tried.edited.move_by_one(&[search], true);
    assert_eq!(tried.edited.schema().actions().len(), 1);
    assert!(!tried.edited.can_move(&[search], true));
    tried.edited.move_by_one(&[search], false);
    assert!(tried.edited.schema().is_empty());
}

#[test]
fn what_was_changed_is_there_again() {
    let mut tried = Tried::new();
    let (search, project) = (tried.key("SearchEverywhere"), tried.key("main.toolbar.Project"));
    tried.edited.move_by_one(&[search], false);
    let separator = tried.edited.add_separator(search);
    assert!(separator.is_some());
    tried.edited.remove(&[project]);
    let added = tried.edited.add(tried.key("General Actions"), vec![Tried::action("SaveAll"), Tried::action("Back")], &tried.system);
    assert_eq!(added, Some(tried.key("Back")));
    assert_eq!(
        tried.group("Left"),
        "Left[VCS Group[main.toolbar.git.Branches main.toolbar.git.MergeRebase] General Actions[- SaveAll Back]]"
    );
    let right = "Right[ExecutionTargetsToolbarGroup[ExecutionTargets] SearchEverywhere - NewUiRunWidget IDE and Project Settings]";
    assert_eq!(tried.group("Right"), right);
    tried.applied();
    // Below an action, and with a group, which becomes a popup.
    let file = tried.system.registry.get("FileMenu").map(|def| tried.system.group_name(def)).expect("the menu");
    let menu = Component::Group { id: "FileMenu".into(), name: file.clone(), popup: false };
    tried.edited.add(tried.key("SaveAll"), vec![menu], &tried.system);
    assert!(tried.group("General Actions").starts_with(&format!("General Actions[- SaveAll {file}*[")));
    tried.applied();
    // Changed itself, at its new place.
    let export = tried.edited.node(tried.key(&file)).expect("the menu").children[1].key;
    tried.edited.move_by_one(&[export], false);
    tried.applied();
    tried.edited.reset(&tried.saved, true, &tried.system);
    assert_eq!(outline(tried.edited.root()), outline(Tried::new().edited.root()));
}

#[test]
fn only_what_is_in_a_part_of_the_toolbar_can_be_changed() {
    let mut tried = Tried::new();
    let [toolbar, left, project, search] = [NAME, "Left", "main.toolbar.Project", "SearchEverywhere"].map(|id| tried.key(id));
    let edited = &tried.edited;
    assert!(!edited.can_change(&[toolbar]) && !edited.can_change(&[left]) && !edited.can_change(&[left, project]));
    assert!(edited.can_change(&[project, search]) && !edited.can_change(&[]));
    assert!(!edited.can_add_at(toolbar) && edited.can_add_at(left) && edited.can_add_at(project));
    assert!(!edited.can_move(&[project, search], true) && !edited.can_move(&[project], false));
    // The toolbar over selected text can be changed at its top too.
    let floating = EditedGroup::new("Floating.CodeToolbar", "Floating Code Toolbar", &tried.saved, &tried.system).expect("the toolbar");
    let (root, first) = (floating.root().key, floating.root().children[0].key);
    assert!(floating.can_add_at(root) && !floating.can_change(&[root]) && floating.can_change(&[first]));
    tried.edited.remove(&[search]);
    assert!(tried.edited.node(search).is_none());
}

#[test]
fn rows_are_dropped_beside_others_and_into_groups() {
    let mut tried = Tried::new();
    let ids =
        ["main.toolbar.Project", "VCS Group", "main.toolbar.git.Branches", "Left", "Right", "SearchEverywhere", "IDE and Project Settings"];
    let [project, vcs, branches, left, right, search, settings] = ids.map(|id| tried.key(id));
    let edited = &tried.edited;
    assert!(!edited.can_drop(project, vcs, DropAt::Above) && edited.can_drop(project, vcs, DropAt::Below));
    assert!(edited.can_drop(project, vcs, DropAt::Into) && !edited.can_drop(project, left, DropAt::Into));
    assert!(!edited.can_drop(project, right, DropAt::Above) && edited.can_drop(project, right, DropAt::Into));
    assert!(!edited.can_drop(vcs, branches, DropAt::Below) && !edited.can_drop(left, right, DropAt::Into));
    assert!(!edited.can_drop(project, search, DropAt::Into));
    tried.edited.drop(project, vcs, DropAt::Below);
    assert!(tried.group("Left").starts_with("Left[VCS Group[main.toolbar.git.Branches main.toolbar.git.MergeRebase] main.toolbar.Project"));
    tried.edited.drop(settings, search, DropAt::Above);
    tried.edited.drop(branches, search, DropAt::Above);
    tried.edited.drop(project, vcs, DropAt::Into);
    let right = "Right[ExecutionTargetsToolbarGroup[ExecutionTargets] NewUiRunWidget IDE and Project Settings main.toolbar.git.Branches SearchEverywhere]";
    assert_eq!(tried.group("Right"), right);
    assert_eq!(tried.group("Left"), "Left[VCS Group[main.toolbar.git.MergeRebase main.toolbar.Project] General Actions[-]]");
    tried.applied();
}

#[test]
fn changes_of_other_groups_stay() {
    let mut tried = Tried::new();
    let path = vec!["Floating Code Toolbar".to_owned()];
    let foreign = ActionUrl { path, component: Tried::action("SaveAll"), change: Change::Added, position: 0 };
    let icons = BTreeMap::from([("SaveAll".to_owned(), "Back".to_owned())]);
    tried.saved = CustomActionsSchema::new(vec![foreign.clone()], icons);
    tried.edited.reset(&tried.saved, false, &tried.system);
    tried.edited.remove(&[tried.key("SearchEverywhere")]);
    let saved = tried.edited.optimize(&tried.system);
    assert_eq!((saved.actions().len(), saved.icon("SaveAll")), (2, Some("Back")));
    assert!(saved.actions().contains(&foreign));
    let defaults = tried.edited.defaults(&saved);
    assert_eq!((defaults.actions(), defaults.icons().len()), ([foreign].as_slice(), 0));
}

#[test]
fn a_menu_shows_the_changes() {
    let mut tried = Tried::new();
    let (id, name) = ("Floating.CodeToolbar", "Floating Code Toolbar");
    let menu = |schema: &CustomActionsSchema| tried.system.customized_menu(id, name, schema, None);
    assert_eq!(menu(&CustomActionsSchema::default()), tried.system.registry.menu(id));
    let mut edited = EditedGroup::new(id, name, &tried.saved, &tried.system).expect("the toolbar");
    let (root, extract) = (edited.root().key, key(edited.root(), "Extract").expect("the group"));
    let first = edited.node(extract).expect("the group").children[0].key;
    edited.remove(&[first]);
    let help = Component::Group { id: "HelpMenu".into(), name: "Help".into(), popup: false };
    edited.add(root, vec![Component::Separator, help, Tried::action("SaveAll")], &tried.system);
    tried.saved = edited.optimize(&tried.system);
    let shown = tried.system.customized_menu(id, name, &tried.saved, None);
    let before = tried.system.registry.menu(id);
    let children = |menu: &[MenuEntry], group: &str| {
        menu.iter().find_map(|entry| match entry {
            MenuEntry::Submenu { id, children, .. } if id == group => Some(children.clone()),
            _ => None,
        })
    };
    let extract = "Floating.CodeToolbar.Extract";
    assert_eq!(children(&shown, extract).expect("the group"), children(&before, extract).expect("the group")[1..]);
    let (end, before) = (&shown[before.len()..], tried.system.registry.menu("HelpMenu"));
    assert!(matches!(&end[0], MenuEntry::Separator(None)) && matches!(&end[2], MenuEntry::Action { id, .. } if id == "SaveAll"));
    assert!(matches!(&end[1], MenuEntry::Submenu { id, children, .. } if id == "HelpMenu" && *children == before));
}
