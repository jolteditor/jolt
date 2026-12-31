//! Where projects and groups can be dragged in the list.

use jolt_ui::DropPlace;
use jolt_ui::tree::AtRow;
use jolt_util::machine_path::{Machine, MachinePathBuf};

use super::listing::Item;
use crate::groups::{GroupId, Groups};

/// The part of a group's line at its top, and at its bottom, where another group goes beside it instead of into it.
const BESIDE: f32 = 0.25;

/// What the list has, asked about while the list is busy with the drag.
#[derive(Default)]
pub(super) struct Places {
    pub groups: Groups,
    /// Those in no group.
    pub pinned: Vec<MachinePathBuf>,
    /// Those that are open, or that have an open worktree, in groups and pinned too.
    pub open: Vec<MachinePathBuf>,
    /// The projects' part of the folded list.
    pub cells: Vec<Item>,
    /// What is found has no order of its own to change.
    pub searches: bool,
}

/// Something that goes to another place in the list. One beside another is above or, with true, below it.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Move {
    /// A group into another one, or into none.
    Group { id: GroupId, into: Option<GroupId>, beside: Option<(GroupId, bool)> },
    /// A project into a group.
    IntoGroup { root: MachinePathBuf, into: GroupId, beside: Option<(MachinePathBuf, bool)> },
    /// A project beside one that is in no group.
    Beside { root: MachinePathBuf, other: MachinePathBuf, below: bool },
    /// A project out of its group.
    Out(MachinePathBuf),
}

impl Places {
    /// Where what is dragged would drop at another line, if it can.
    pub fn place(&self, moved: &Item, other: &Item, at: AtRow) -> Option<DropPlace> {
        let shows_inside = |id: &GroupId| {
            let group = self.groups.get(*id).filter(|group| !group.collapsed);
            group.is_some_and(|group| !group.projects.is_empty() || self.groups.inside(Some(*id)).next().is_some())
        };
        let place = match (moved, other) {
            (Item::Group(_), Item::Group(_)) if at.part < BESIDE => DropPlace::Above,
            (Item::Group(_), Item::Group(other)) if at.part >= 1. - BESIDE && !shows_inside(other) => DropPlace::Below,
            (_, Item::Place(_) | Item::Group(_)) => DropPlace::On,
            _ => DropPlace::beside(at.above_middle),
        };
        self.dropped(moved, other, place).map(|_| place)
    }

    /// What dropping it there does. A closed project in no group has no place among the others: those are in the order in which they were
    /// used, unless they are pinned.
    pub fn dropped(&self, moved: &Item, other: &Item, place: DropPlace) -> Option<Move> {
        if self.searches || moved == other || self.machine_of(moved)? != self.machine_of(other)? {
            return None;
        }
        let below = place == DropPlace::Below;
        match (moved, other) {
            (&Item::Group(id), Item::Place(machine)) => {
                let is_last = self.groups.on(machine).last().is_some_and(|last| last.id == id);
                (!is_last).then_some(Move::Group { id, into: None, beside: None })
            }
            (&Item::Group(id), &Item::Group(other)) => {
                let is_into = place == DropPlace::On;
                let into = if is_into { Some(other) } else { self.groups.get(other)?.into };
                let is_there = is_into && self.groups.get(id)?.into == into;
                let beside = (!is_into).then_some((other, below));
                (!is_there && self.groups.can_move(id, into)).then_some(Move::Group { id, into, beside })
            }
            (Item::Project(root), Item::Place(_)) => self.groups.of(root).map(|_| Move::Out(root.clone())),
            (Item::Project(root), &Item::Group(into)) => {
                let is_there = self.groups.of(root).is_some_and(|group| group.id == into);
                (!is_there).then(|| Move::IntoGroup { root: root.clone(), into, beside: None })
            }
            (Item::Project(root), Item::Project(other)) => self.beside(root, other, below),
            _ => None,
        }
    }

    /// Where a line that can be dragged, or dragged to, is.
    fn machine_of(&self, item: &Item) -> Option<Machine> {
        match item {
            Item::Place(machine) => Some(machine.clone()),
            Item::Group(id) => Some(self.groups.get(*id)?.machine.clone()),
            Item::Project(root) => Some(root.machine()),
            _ => None,
        }
    }

    fn beside(&self, root: &MachinePathBuf, other: &MachinePathBuf, below: bool) -> Option<Move> {
        if let Some(group) = self.groups.of(other) {
            return Some(Move::IntoGroup { root: root.clone(), into: group.id, beside: Some((other.clone(), below)) });
        }
        let is_grouped = self.groups.of(root).is_some();
        let can = match self.pinned.contains(other) {
            true => is_grouped || self.pinned.contains(root),
            false => self.open.contains(other) && self.open.contains(root) && !self.pinned.contains(root),
        };
        can.then(|| Move::Beside { root: root.clone(), other: other.clone(), below })
    }

    /// Takes a project or a group past the next one of its kind beside it, up or `down`.
    pub fn step(&self, item: &Item, down: bool) -> Option<Move> {
        if self.searches {
            return None;
        }
        match item {
            &Item::Group(id) => {
                let group = self.groups.get(id)?;
                let into = group.into;
                let others = self.groups.inside(into).filter(|other| other.machine == group.machine);
                let others: Vec<_> = others.map(|group| group.id).collect();
                Some(Move::Group { id, into, beside: Some((*next(&others, &id, down)?, down)) })
            }
            Item::Project(root) => {
                let others = match self.groups.of(root) {
                    Some(group) => group.projects.clone(),
                    None if self.pinned.contains(root) => {
                        let machine = root.machine();
                        self.pinned.iter().filter(|other| other.machine() == machine).cloned().collect()
                    }
                    None => {
                        let machine = root.machine();
                        let is_free = |other: &&MachinePathBuf| {
                            other.machine() == machine && !self.pinned.contains(other) && self.groups.of(other).is_none()
                        };
                        self.open.iter().filter(is_free).cloned().collect()
                    }
                };
                self.beside(root, next(&others, root, down)?, down)
            }
            _ => None,
        }
    }
}

/// The one after `item`, or before it.
fn next<'a, T: PartialEq>(all: &'a [T], item: &T, down: bool) -> Option<&'a T> {
    let at = all.iter().position(|other| other == item)?;
    if down { all.get(at + 1) } else { all.get(at.checked_sub(1)?) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(root: &str) -> Item {
        Item::Project(root.into())
    }

    /// Clients with Harbor in it, and Tools. `/a` is in Clients, `/b` and `/c` are in Harbor; `/p` and `/q` are pinned, `/b`, `/p`, `/x`
    /// and `/y` open, and `/z` is closed.
    fn places() -> (Places, [GroupId; 3]) {
        let mut groups = Groups::default();
        let mut add = |into| groups.add(into, &Machine::Local);
        let clients = add(None);
        let ids = [clients, add(Some(clients)), add(None)];
        for (root, into) in [("/a", clients), ("/b", ids[1]), ("/c", ids[1])] {
            groups.put(root.as_ref(), into, None);
        }
        let roots = |roots: &[&str]| roots.iter().map(MachinePathBuf::from).collect();
        (Places { groups, pinned: roots(&["/p", "/q"]), open: roots(&["/b", "/p", "/x", "/y"]), ..Places::default() }, ids)
    }

    fn at(part: f32) -> AtRow {
        AtRow { strict: true, above_middle: part < 0.5, part }
    }

    #[test]
    fn projects_go_into_groups_and_beside_others() {
        let (places, [clients, harbor, _]) = places();
        // Wherever the pointer is at a group.
        for part in [0.1, 0.5, 0.9] {
            assert_eq!(places.place(&project("/z"), &Item::Group(clients), at(part)), Some(DropPlace::On));
        }
        assert_eq!(places.place(&project("/a"), &Item::Group(clients), at(0.5)), None, "it is there");
        let into = Move::IntoGroup { root: "/z".into(), into: harbor, beside: Some(("/b".into(), true)) };
        assert_eq!(places.dropped(&project("/z"), &project("/b"), DropPlace::Below), Some(into));
        // Among the pinned ones only another of those, or one that leaves its group.
        let place = |moved, other| places.place(&project(moved), &project(other), at(0.2));
        assert_eq!(
            [place("/q", "/p"), place("/a", "/p"), place("/x", "/p"), place("/z", "/p")],
            [Some(DropPlace::Above), Some(DropPlace::Above), None, None]
        );
        assert_eq!(
            [place("/y", "/x"), place("/p", "/x"), place("/a", "/x"), place("/x", "/z")],
            [Some(DropPlace::Above), None, None, None]
        );
        assert_eq!([place("/a", "/a"), place("/b", "/a"), place("/b", "/x")], [None, Some(DropPlace::Above), Some(DropPlace::Above)]);
        assert_eq!(places.dropped(&project("/a"), &Item::Place(Machine::Local), DropPlace::On), Some(Move::Out("/a".into())));
        assert_eq!(places.dropped(&project("/p"), &Item::Place(Machine::Local), DropPlace::On), None);
    }

    #[test]
    fn groups_go_into_others_and_beside_them() {
        let (mut places, [clients, harbor, tools]) = places();
        let place = |places: &Places, moved, other, part| places.place(&Item::Group(moved), &Item::Group(other), at(part));
        let into = |part| place(&places, tools, clients, part);
        assert_eq!([into(0.1), into(0.5), into(0.9)], [Some(DropPlace::Above), Some(DropPlace::On), Some(DropPlace::On)]);
        // What is in an open one is below its line.
        places.groups.set_collapsed(clients, true);
        assert_eq!(place(&places, tools, clients, 0.9), Some(DropPlace::Below));
        assert_eq!(place(&places, harbor, clients, 0.5), None, "it is there");
        assert_eq!(place(&places, clients, harbor, 0.5), None, "that is in it");
        let out = Move::Group { id: harbor, into: None, beside: Some((tools, false)) };
        assert_eq!(places.dropped(&Item::Group(harbor), &Item::Group(tools), DropPlace::Above), Some(out));
        assert_eq!(places.dropped(&Item::Group(tools), &Item::Place(Machine::Local), DropPlace::On), None, "it is the last one");
        assert!(places.dropped(&Item::Group(harbor), &Item::Place(Machine::Local), DropPlace::On).is_some());
        assert_eq!(places.dropped(&Item::Group(harbor), &project("/p"), DropPlace::Above), None);
        places.searches = true;
        assert_eq!(places.dropped(&Item::Group(harbor), &Item::Group(tools), DropPlace::Above), None);
    }

    #[test]
    fn keys_go_past_the_next_one() {
        let (places, [clients, harbor, tools]) = places();
        let beside = |root: &str, other: &str, below| Some(Move::Beside { root: root.into(), other: other.into(), below });
        assert_eq!(places.step(&project("/p"), true), beside("/p", "/q", true));
        assert_eq!(places.step(&project("/y"), false), beside("/y", "/x", false));
        assert_eq!(places.step(&project("/q"), true), None, "the open ones are below the pinned ones");
        assert_eq!(places.step(&project("/z"), false), None);
        let down = Move::IntoGroup { root: "/b".into(), into: harbor, beside: Some(("/c".into(), true)) };
        assert_eq!(places.step(&project("/b"), true), Some(down));
        let up = Move::Group { id: tools, into: None, beside: Some((clients, false)) };
        assert_eq!(places.step(&Item::Group(tools), false), Some(up));
        assert_eq!(places.step(&Item::Group(harbor), true), None);
    }
}
