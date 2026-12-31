//! The groups that projects are in: folders that are only in the list of projects, with other groups in them if the user wants. A
//! project is in one or in none. IntelliJ has them on its Welcome screen, without any in another (`ProjectGroup`).

use std::collections::HashSet;

use jolt_settings::AppProperties;
use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf};
use serde_json::{Value, json};

const PROPERTY: &str = "projects.groups";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct GroupId(u64);

impl GroupId {
    pub fn parse(text: &str) -> Option<Self> {
        text.parse().ok().map(Self)
    }
}

impl std::fmt::Display for GroupId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Group {
    pub id: GroupId,
    pub name: String,
    /// Where its projects are.
    pub machine: Machine,
    /// The one that it is in.
    pub into: Option<GroupId>,
    pub projects: Vec<MachinePathBuf>,
    pub collapsed: bool,
}

/// All groups. Those in the same one, or in none, are in their order.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Groups(Vec<Group>);

impl Groups {
    pub fn load() -> Self {
        // A worktree has its place below the repository's own folder.
        let owner = |root: MachinePathBuf| crate::git::main_of(&root).unwrap_or(root);
        AppProperties::get(PROPERTY).map(|stored| Self::read(&stored, owner)).unwrap_or_default()
    }

    pub fn store(&self) {
        AppProperties::set(PROPERTY, self.written());
    }

    /// The stored groups, without what can't be: a project in several, or a group in itself.
    fn read(stored: &Value, owner: impl Fn(MachinePathBuf) -> MachinePathBuf) -> Self {
        let mut known = HashSet::new();
        let mut read = |stored: &Value| {
            let projects = stored["projects"].as_array().map(Vec::as_slice).unwrap_or_default();
            let machine = stored["server"].as_str().map_or(Machine::Local, |server| Machine::Server(server.into()));
            let projects = projects.iter().filter_map(|root| Some(owner(MachinePathBuf::from(root.as_str()?))));
            Some(Group {
                id: GroupId(stored["id"].as_u64()?),
                name: stored["name"].as_str()?.to_owned(),
                into: stored["into"].as_u64().map(GroupId),
                projects: projects.filter(|root| root.machine() == machine && known.insert(root.clone())).collect(),
                machine,
                collapsed: stored["collapsed"].as_bool().unwrap_or_default(),
            })
        };
        let mut groups = Self::default();
        for group in stored.as_array().into_iter().flatten().filter_map(&mut read) {
            if groups.get(group.id).is_none() {
                groups.0.push(group);
            }
        }
        for index in 0..groups.0.len() {
            let Group { id, into, .. } = groups.0[index];
            if into.is_some_and(|into| !groups.can_move(id, Some(into))) {
                groups.0[index].into = None;
            }
        }
        groups
    }

    fn written(&self) -> Value {
        let group = |group: &Group| {
            let projects: Vec<_> = group.projects.iter().map(|root| root.to_stored()).collect();
            let into = group.into.map(|into| into.0);
            let mut stored =
                json!({ "id": group.id.0, "name": group.name, "into": into, "projects": projects, "collapsed": group.collapsed });
            if let Machine::Server(server) = &group.machine {
                stored["server"] = server.as_ref().into();
            }
            stored
        };
        self.0.iter().map(group).collect()
    }

    pub fn get(&self, id: GroupId) -> Option<&Group> {
        self.0.iter().find(|group| group.id == id)
    }

    fn get_mut(&mut self, id: GroupId) -> Option<&mut Group> {
        self.0.iter_mut().find(|group| group.id == id)
    }

    /// Those that are directly in another one, or in none.
    pub fn inside(&self, into: Option<GroupId>) -> impl Iterator<Item = &Group> {
        self.0.iter().filter(move |group| group.into == into)
    }

    /// Those of a computer that are in none.
    pub fn on<'a>(&'a self, machine: &'a Machine) -> impl Iterator<Item = &'a Group> {
        self.inside(None).filter(move |group| group.machine == *machine)
    }

    /// The one that a project is in.
    pub fn of(&self, root: &MachinePath) -> Option<&Group> {
        self.0.iter().find(|group| group.projects.iter().any(|project| project == root))
    }

    /// A group and those that it is in, the outermost first.
    pub fn down_to(&self, id: Option<GroupId>) -> Vec<&Group> {
        let mut path: Vec<&Group> = Vec::new();
        let mut next = id;
        while let Some(group) = next.and_then(|id| self.get(id)).filter(|group| path.iter().all(|other| other.id != group.id)) {
            path.push(group);
            next = group.into;
        }
        path.reverse();
        path
    }

    /// Whether a group is another one or somewhere in it.
    pub fn is_within(&self, id: GroupId, other: GroupId) -> bool {
        self.down_to(Some(id)).iter().any(|group| group.id == other)
    }

    /// A group's name after those of the ones that it is in.
    pub fn path(&self, id: GroupId) -> String {
        let names: Vec<_> = self.down_to(Some(id)).into_iter().map(|group| group.name.as_str()).collect();
        names.join(" / ")
    }

    /// All groups with each before those in it, as the list has them.
    pub fn in_order(&self) -> Vec<&Group> {
        let mut groups = Vec::new();
        self.add_inside(None, &mut groups);
        groups
    }

    fn add_inside<'a>(&'a self, into: Option<GroupId>, groups: &mut Vec<&'a Group>) {
        for group in self.inside(into) {
            groups.push(group);
            self.add_inside(Some(group.id), groups);
        }
    }

    /// The projects in a group as the list has them: those of the groups in it, then its own. With none those of all groups.
    pub fn projects(&self, of: Option<GroupId>) -> Vec<MachinePathBuf> {
        let mut projects: Vec<_> = self.inside(of).flat_map(|group| self.projects(Some(group.id))).collect();
        projects.extend(of.and_then(|id| self.get(id)).into_iter().flat_map(|group| group.projects.iter().cloned()));
        projects
    }

    /// Makes a group after those that are in `into`, or after the others on a computer, with a name that none of them has.
    pub fn add(&mut self, into: Option<GroupId>, machine: &Machine) -> GroupId {
        const NAME: &str = "New Group";
        let id = GroupId(self.0.iter().map(|group| group.id.0 + 1).max().unwrap_or_default());
        let mut names = std::iter::once(NAME.to_owned()).chain((2..).map(|number| format!("{NAME} {number}")));
        let has = |name: &String| self.inside(into).any(|group| group.machine == *machine && group.name == *name);
        let name = names.find(|name| !has(name)).unwrap_or_default();
        self.0.push(Group { id, name, machine: machine.clone(), into, projects: Vec::new(), collapsed: false });
        id
    }

    /// Whether another group beside this one has the name.
    pub fn is_taken(&self, name: &str, id: GroupId) -> bool {
        self.get(id).is_some_and(|group| {
            let mut others = self.inside(group.into).filter(|other| other.id != id && other.machine == group.machine);
            others.any(|other| other.name == name)
        })
    }

    pub fn rename(&mut self, id: GroupId, name: &str) {
        if let Some(group) = self.get_mut(id) {
            group.name = name.to_owned();
        }
    }

    pub fn set_collapsed(&mut self, id: GroupId, collapsed: bool) {
        if let Some(group) = self.get_mut(id) {
            group.collapsed = collapsed;
        }
    }

    /// Deletes a group. What is in it goes to the one that it is in. Gives the projects that are in none now.
    pub fn delete(&mut self, id: GroupId) -> Vec<MachinePathBuf> {
        let Some(at) = self.0.iter().position(|group| group.id == id) else { return Vec::new() };
        let before = self.0[..at].iter().filter(|group| group.into != Some(id)).count();
        let deleted = self.0.remove(at);
        let (mut inside, others): (Vec<_>, Vec<_>) = std::mem::take(&mut self.0).into_iter().partition(|group| group.into == Some(id));
        inside.iter_mut().for_each(|group| group.into = deleted.into);
        self.0 = others;
        // They take its place.
        drop(self.0.splice(before..before, inside));
        match deleted.into.and_then(|into| self.get_mut(into)) {
            Some(group) => {
                group.projects.extend(deleted.projects);
                Vec::new()
            }
            None => deleted.projects,
        }
    }

    /// Puts a project into a group: above or below another one there, or after all of them.
    pub fn put(&mut self, root: &MachinePath, into: GroupId, beside: Option<(&MachinePath, bool)>) {
        self.take_out(root);
        let Some(group) = self.get_mut(into).filter(|group| group.machine == root.machine()) else { return };
        let place = beside.and_then(|(other, below)| Some(group.projects.iter().position(|root| root == other)? + usize::from(below)));
        group.projects.insert(place.unwrap_or(group.projects.len()), root.to_owned());
    }

    /// Takes a project out of the group that it is in. Whether it was in one.
    pub fn take_out(&mut self, root: &MachinePath) -> bool {
        let count = |groups: &Self| groups.0.iter().map(|group| group.projects.len()).sum::<usize>();
        let before = count(self);
        self.0.iter_mut().for_each(|group| group.projects.retain(|project| project != root));
        count(self) != before
    }

    /// Whether a group can go into another one, which has to be on the same computer, and not in it.
    pub fn can_move(&self, id: GroupId, into: Option<GroupId>) -> bool {
        let machine = |id| self.get(id).map(|group| &group.machine);
        into.is_none_or(|into| machine(into).is_some() && machine(into) == machine(id) && !self.is_within(into, id))
    }

    /// Takes out what is on a computer.
    pub fn remove_machine(&mut self, machine: &Machine) {
        self.0.retain(|group| group.machine != *machine);
    }

    /// Puts a group into another one, or into none: above or below one there, or after all of them.
    pub fn move_group(&mut self, id: GroupId, into: Option<GroupId>, beside: Option<(GroupId, bool)>) {
        let at = self.0.iter().position(|group| group.id == id).filter(|_| self.can_move(id, into));
        let Some(at) = at.filter(|_| beside.is_none_or(|(other, _)| other != id)) else { return };
        let group = Group { into, ..self.0.remove(at) };
        let place = beside.and_then(|(other, below)| Some(self.0.iter().position(|group| group.id == other)? + usize::from(below)));
        self.0.insert(place.unwrap_or(self.0.len()), group);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(groups: &Groups) -> Vec<String> {
        groups.in_order().into_iter().map(|group| groups.path(group.id)).collect()
    }

    fn projects(groups: &Groups, of: Option<GroupId>) -> Vec<String> {
        groups.projects(of).iter().map(|root| root.to_string_lossy().into_owned()).collect()
    }

    /// Clients with Harbor and Nordlicht in it, then Tools.
    fn some() -> (Groups, [GroupId; 4]) {
        let mut groups = Groups::default();
        let mut add = |name: &str, into| {
            let id = groups.add(into, &Machine::Local);
            groups.rename(id, name);
            id
        };
        let clients = add("Clients", None);
        let ids = [clients, add("Harbor", Some(clients)), add("Tools", None), add("Nordlicht", Some(clients))];
        for (root, at) in [("/a", 0), ("/b", 1), ("/c", 1), ("/d", 2)] {
            groups.put(MachinePath::new(root), ids[at], None);
        }
        (groups, ids)
    }

    #[test]
    fn have_groups_and_projects_in_them() {
        let (groups, [clients, harbor, tools, nordlicht]) = some();
        assert_eq!(names(&groups), ["Clients", "Clients / Harbor", "Clients / Nordlicht", "Tools"]);
        assert_eq!(projects(&groups, Some(clients)), ["/b", "/c", "/a"]);
        assert_eq!(projects(&groups, None), ["/b", "/c", "/a", "/d"]);
        assert_eq!(groups.of(MachinePath::new("/c")).map(|group| group.id), Some(harbor));
        assert!(groups.is_within(nordlicht, clients) && groups.is_within(tools, tools) && !groups.is_within(clients, harbor));
    }

    #[test]
    fn new_ones_have_a_name_of_no_other_beside_them() {
        let (mut groups, [clients, ..]) = some();
        for (into, name) in [(None, "New Group"), (None, "New Group 2"), (Some(clients), "New Group"), (None, "New Group 3")] {
            let id = groups.add(into, &Machine::Local);
            assert_eq!(groups.get(id).unwrap().name, name);
        }
        assert!(groups.is_taken("Tools", clients) && !groups.is_taken("Clients", clients) && !groups.is_taken("Harbor", clients));
    }

    #[test]
    fn leave_what_is_in_them_when_deleted() {
        let (mut groups, [clients, harbor, tools, _]) = some();
        assert!(groups.delete(harbor).is_empty());
        assert_eq!(projects(&groups, Some(clients)), ["/a", "/b", "/c"]);
        assert_eq!(names(&groups), ["Clients", "Clients / Nordlicht", "Tools"]);
        assert_eq!(groups.delete(clients), ["/a", "/b", "/c"].map(MachinePathBuf::from));
        assert_eq!(names(&groups), ["Nordlicht", "Tools"]);
        assert_eq!(groups.delete(tools), [MachinePathBuf::from("/d")]);
    }

    #[test]
    fn move_beside_and_into_others() {
        let (mut groups, [clients, harbor, tools, nordlicht]) = some();
        groups.move_group(tools, None, Some((clients, false)));
        assert_eq!(names(&groups), ["Tools", "Clients", "Clients / Harbor", "Clients / Nordlicht"]);
        groups.move_group(harbor, Some(clients), Some((nordlicht, true)));
        assert_eq!(names(&groups), ["Tools", "Clients", "Clients / Nordlicht", "Clients / Harbor"]);
        groups.move_group(tools, Some(harbor), None);
        assert_eq!(names(&groups), ["Clients", "Clients / Nordlicht", "Clients / Harbor", "Clients / Harbor / Tools"]);
        // Not into what is in it.
        let before = groups.clone();
        groups.move_group(clients, Some(tools), None);
        groups.move_group(clients, Some(clients), None);
        assert_eq!(groups, before);
        groups.move_group(harbor, None, None);
        assert_eq!(names(&groups), ["Clients", "Clients / Nordlicht", "Harbor", "Harbor / Tools"]);
    }

    #[test]
    fn have_a_project_once() {
        let (mut groups, [clients, harbor, ..]) = some();
        groups.put(MachinePath::new("/d"), harbor, Some((MachinePath::new("/b"), true)));
        assert_eq!(projects(&groups, Some(clients)), ["/b", "/d", "/c", "/a"]);
        groups.put(MachinePath::new("/c"), harbor, Some((MachinePath::new("/b"), false)));
        assert_eq!(projects(&groups, Some(harbor)), ["/c", "/b", "/d"]);
        assert!(groups.take_out(MachinePath::new("/c")) && !groups.take_out(MachinePath::new("/c")));
    }

    #[test]
    fn are_read_as_they_were_written() {
        let (mut groups, [_, harbor, ..]) = some();
        groups.set_collapsed(harbor, true);
        assert_eq!(Groups::read(&groups.written(), |root| root), groups);
    }

    #[test]
    fn are_read_without_what_cannot_be() {
        let stored = json!([
            { "id": 1, "name": "A", "into": 2, "projects": ["/a", "/a", "/tree"] },
            { "id": 2, "name": "B", "into": 1, "projects": ["/a", "/b"] },
            { "id": 2, "name": "C" },
            { "id": 3, "name": "D", "into": 9 },
            { "name": "E" },
            "F",
        ]);
        let groups = Groups::read(&stored, |root| if root == MachinePath::new("/tree") { "/main".into() } else { root });
        assert_eq!(names(&groups), ["A", "A / B", "D"]);
        assert_eq!(projects(&groups, None), ["/b", "/a", "/main"]);
        assert_eq!(Groups::read(&json!("groups"), |root| root), Groups::default());
    }
}
