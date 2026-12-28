// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/rebase/interactive/GitRebaseTodoModel.kt
// - plugins/git4idea/backend/src/rebase/interactive/GitRebaseTodoModelConverter.kt
// - plugins/git4idea/backend/src/rebase/interactive/dialog/GitRebaseCommitsTableModel.kt
// - plugins/git4idea/backend/src/rebase/interactive/dialog/ChangeEntryStateActions.kt (getIndicesToUnite, SquashAction)
// - plugins/git4idea/backend/src/rebase/GitSquashedCommitsMessage.kt

//! The list of an interactive rebase: the commits, the oldest first, and what becomes of each. Commits that go into another one
//! stand below it.

use std::collections::HashSet;
use std::sync::Arc;

use jolt_git::{Commit, RebaseAction, RebaseEntry};

/// `REBASE_SQUASH_SEPARATOR`.
const SEPARATOR: &str = "\n\n\n";
/// How many states of the list can be gone back to (`SavedStates.MAX_SIZE`).
const MOST_STATES: usize = 10;

/// What a line of the list is for: a commit, or a branch that moves to the commit above it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TodoEntry {
    /// The commit's hash, or the branch's full name.
    pub commit: String,
    /// The commit's message; none for a branch.
    pub message: Option<String>,
}

/// A line of the list (`GitRebaseTodoModel.Element`). One that goes into the commit above it has [`RebaseAction::Fixup`]: it and
/// all of that kind around it are a group with the first line above them (`UniteRoot`, `UniteChild`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Element {
    pub entry: Arc<TodoEntry>,
    pub action: RebaseAction,
}

/// `GitRebaseTodoModel`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TodoModel {
    elements: Vec<Element>,
}

/// The commit that a message is meant to go into, by the start of its message (`AUTOSQUASH_SUBJECT_REGEX`).
fn autosquash_target(message: &str) -> Option<&str> {
    autosquash(message).map(|(_, target)| target)
}

fn autosquash(message: &str) -> Option<(&str, &str)> {
    let subject = message.lines().next()?;
    let (kind, target) = subject.split_once("! ")?;
    (["fixup", "squash", "amend"].contains(&kind) && !target.is_empty()).then_some((kind, target))
}

/// `trimAutosquashSubject`: a message without the subject that only says where it goes.
fn without_autosquash_subject(message: &str) -> &str {
    if autosquash(message).is_none() {
        return message;
    }
    message.split_once('\n').map_or("", |(_, body)| body.trim())
}

/// `prettySquash`: the messages after one another, each once, without the subjects that only say into which of them they go.
pub(crate) fn squashed_message(messages: &[&str]) -> String {
    let subjects: HashSet<&str> = messages
        .iter()
        .filter(|message| autosquash_target(message).is_none())
        .map(|message| message.lines().next().unwrap_or_default())
        .collect();
    let mut shown: Vec<&str> = Vec::new();
    for message in messages {
        let is_part = autosquash_target(message).is_some_and(|target| subjects.contains(target));
        let message = if is_part { without_autosquash_subject(message) } else { message };
        if (!is_part || !message.is_empty()) && !shown.contains(&message) {
            shown.push(message);
        }
    }
    shown.join(SEPARATOR)
}

impl TodoModel {
    /// The list as git starts it for `commits`, the oldest first. `arranges`: commits whose messages say so go into the ones they are
    /// for (`rebase.autoSquash`). `branches`, with their commits, move along (`rebase.updateRefs`).
    pub fn new(commits: &[Commit], arranges: bool, branches: &[(String, String)]) -> Self {
        let mut elements = Vec::with_capacity(commits.len());
        let mut branches_here = Vec::new();
        for group in if arranges { arranged(commits) } else { (0..commits.len()).map(|index| vec![index]).collect() } {
            let start = elements.len();
            for index in group {
                let commit = &commits[index];
                let entry = Arc::new(TodoEntry { commit: commit.hash.clone(), message: Some(commit.message.clone()) });
                let is_part = elements.len() > start;
                elements.push(Element { entry, action: if is_part { RebaseAction::Fixup } else { RebaseAction::Pick } });
                if is_part && let Some(message) = amended_message(&elements[start], &commit.message) {
                    elements[start].action = RebaseAction::Reword(message);
                }
                branches_here.extend(branches.iter().filter(|(_, at)| *at == commit.hash).map(|(branch, _)| branch.clone()));
            }
            elements.extend(
                branches_here.drain(..).map(|branch| Element {
                    entry: Arc::new(TodoEntry { commit: branch, message: None }),
                    action: RebaseAction::UpdateRef,
                }),
            );
        }
        Self { elements }
    }

    /// The commits by their hashes alone.
    pub fn of_commits(hashes: &[String]) -> Self {
        let entry = |commit: &String| Arc::new(TodoEntry { commit: commit.clone(), message: None });
        Self { elements: hashes.iter().map(|commit| Element { entry: entry(commit), action: RebaseAction::Pick }).collect() }
    }

    pub fn elements(&self) -> &[Element] {
        &self.elements
    }

    /// `convertToEntries`.
    pub fn entries(&self) -> Vec<RebaseEntry> {
        self.elements.iter().map(|element| RebaseEntry { commit: element.entry.commit.clone(), action: element.action.clone() }).collect()
    }

    /// The message that a commit is to have (`getCommitMessage`).
    pub fn message(&self, index: usize) -> Option<&str> {
        match &self.elements[index] {
            Element { action: RebaseAction::Reword(message), .. } => Some(message),
            element => element.entry.message.as_deref(),
        }
    }

    /// Whether the line goes into one above it (`UniteChild`).
    pub fn is_part(&self, index: usize) -> bool {
        self.elements.get(index).is_some_and(|element| element.action == RebaseAction::Fixup)
    }

    /// Whether others go into this one (`UniteRoot`).
    pub fn is_root(&self, index: usize) -> bool {
        !self.is_part(index) && self.is_part(index + 1)
    }

    /// The line that others go into, or the line itself.
    fn root(&self, index: usize) -> usize {
        (0..=index).rev().find(|index| !self.is_part(*index)).unwrap_or(index)
    }

    /// The last line that goes into this one (`lastChildIndex`), or the line itself.
    fn last_part(&self, root: usize) -> usize {
        (root..).take_while(|index| *index == root || self.is_part(*index)).last().unwrap_or(root)
    }

    fn is_branch(&self, index: usize) -> bool {
        self.elements[index].action == RebaseAction::UpdateRef
    }

    fn any(&self, indices: &[usize], is: impl Fn(&RebaseAction) -> bool) -> bool {
        indices.iter().any(|index| !self.is_branch(*index) && is(&self.elements[*index].action))
    }

    pub fn can_pick(&self, indices: &[usize]) -> bool {
        self.any(indices, |action| *action != RebaseAction::Pick)
    }

    pub fn pick(&mut self, indices: &[usize]) {
        self.keep(indices, &RebaseAction::Pick);
    }

    pub fn can_edit(&self, indices: &[usize]) -> bool {
        self.any(indices, |action| *action != RebaseAction::Edit)
    }

    pub fn edit(&mut self, indices: &[usize]) {
        self.keep(indices, &RebaseAction::Edit);
    }

    pub fn can_reword(&self, index: usize) -> bool {
        !self.is_part(index) && !self.is_branch(index)
    }

    pub fn reword(&mut self, index: usize, message: String) {
        self.keep(&[index], &RebaseAction::Reword(message));
    }

    pub fn can_drop(&self, indices: &[usize]) -> bool {
        self.any(indices, |action| *action != RebaseAction::Drop)
    }

    /// Drops the commits, with those that go into them.
    pub fn drop(&mut self, indices: &[usize]) {
        let (parts, others): (Vec<usize>, Vec<usize>) = indices.iter().partition(|index| self.is_part(**index));
        for index in others.into_iter().filter(|index| !self.is_branch(*index)).collect::<Vec<_>>() {
            for line in index..=self.last_part(index) {
                self.elements[line].action = RebaseAction::Drop;
            }
        }
        for index in descending(&parts) {
            if self.is_part(index) {
                self.take_out(index, RebaseAction::Drop);
            }
        }
    }

    /// `keepCommitAction`. Branches stay as they are.
    fn keep(&mut self, indices: &[usize], action: &RebaseAction) {
        for index in descending(indices) {
            if self.is_part(index) {
                self.take_out(index, action.clone());
            } else if !self.is_branch(index) {
                self.elements[index].action = action.clone();
            }
        }
    }

    /// Takes a part out of its group, to right below it. Its place there (`removeAndMoveUniteChild`).
    fn take_out(&mut self, index: usize, action: RebaseAction) -> usize {
        let last = self.last_part(self.root(index));
        let mut element = self.elements.remove(index);
        element.action = action;
        self.elements.insert(last, element);
        last
    }

    /// Whether lines, in their order, can be made one commit: the others go into the first, or into the one that it goes into.
    pub fn can_unite(&self, indices: &[usize]) -> bool {
        let Some((first, others)) = indices.split_first().filter(|(_, others)| !others.is_empty()) else { return false };
        if indices.iter().any(|index| self.is_branch(*index)) {
            return false;
        }
        let root = self.root(*first);
        others.iter().any(|index| !self.is_part(*index) || self.root(*index) != root)
    }

    /// Makes the lines one commit, which it returns. What goes into them goes along.
    pub fn unite(&mut self, indices: &[usize]) -> usize {
        let root = self.root(indices[0]);
        let mut parts = Vec::new();
        for index in indices[1..].iter().filter(|index| self.root(**index) != root) {
            let lines = if self.is_part(*index) { *index..=*index } else { *index..=self.last_part(*index) };
            parts.extend(lines.filter(|line| !parts.contains(line)).collect::<Vec<_>>());
        }
        if self.elements[root].action == RebaseAction::Drop {
            self.elements[root].action = RebaseAction::Pick;
        }
        let place = self.last_part(root) + 1;
        let moved: Vec<Element> = parts.iter().map(|index| self.elements[*index].clone()).collect();
        for index in descending(&parts) {
            self.elements.remove(index);
        }
        let moved = moved.into_iter().map(|element| Element { action: RebaseAction::Fixup, ..element });
        self.elements.splice(place..place, moved);
        root
    }

    /// Moves a line, with what goes into it, to another place. Between the lines of a group it goes into that, too; a part that is
    /// moved out of its group is a commit of its own again.
    pub fn exchange(&mut self, old: usize, new: usize) {
        let mut lines = old..self.last_part(old) + 1;
        if self.is_part(old) {
            let place = self.take_out(old, RebaseAction::Pick);
            if place == new {
                // It is the last of its group now.
                self.elements[place].action = RebaseAction::Fixup;
                return;
            }
            lines = place..place + 1;
        }
        let place = self.place_for(&lines, new);
        let moved: Vec<Element> = self.elements.drain(lines.clone()).collect();
        self.elements.splice(place..place, moved);
        let end = place + lines.len();
        if self.is_part(end) {
            self.elements[place..end].iter_mut().for_each(|element| element.action = RebaseAction::Fixup);
        }
    }

    /// Where lines go that are to be at `new`: a branch goes around a group (`shiftIndexIfNeeded`).
    fn place_for(&self, lines: &std::ops::Range<usize>, new: usize) -> usize {
        let place = new.min(self.elements.len() - lines.len());
        let goes_up = lines.start > new;
        match self.is_branch(lines.start) {
            true if goes_up && self.is_part(place) => self.root(place),
            true if !goes_up && self.is_root(place) => self.last_part(place),
            _ => place,
        }
    }

    /// The lines that Fixup and Squash make one: those selected, or a single one with the next commit above it that stays
    /// (`getIndicesToUnite`).
    pub fn to_unite(&self, selection: &[usize]) -> Option<Vec<usize>> {
        if self.can_unite(selection) {
            return Some(selection.to_vec());
        }
        let [index] = selection else { return None };
        if self.is_branch(*index) {
            return None;
        }
        let stays =
            |index: &usize| !matches!(self.elements[*index].action, RebaseAction::Fixup | RebaseAction::Drop | RebaseAction::UpdateRef);
        let root = (0..*index).rev().find(stays)?;
        let indices = vec![root, *index];
        self.can_unite(&indices).then_some(indices)
    }

    /// Makes lines one commit with all of their messages (`SquashAction.performEntryAction`), and returns it.
    pub fn squash(&mut self, indices: &[usize]) -> usize {
        let root = self.root(indices[0]);
        let parts_before = self.last_part(root) - root;
        let root = self.unite(indices);
        // What was in the group before is in its message.
        let lines = std::iter::once(root).chain(root + 1 + parts_before..=self.last_part(root));
        let messages: Vec<&str> = match parts_before {
            0 => (root..=self.last_part(root)).filter_map(|index| self.elements[index].entry.message.as_deref()).collect(),
            _ => lines.filter_map(|index| self.message(index)).collect(),
        };
        let message = squashed_message(&messages);
        self.reword(root, message);
        root
    }
}

fn descending(indices: &[usize]) -> Vec<usize> {
    let mut indices = indices.to_vec();
    indices.sort_unstable_by(|a, b| b.cmp(a));
    indices
}

/// The message of a commit that another one goes into by its message, if that changes it (`amendCommitMessage`).
fn amended_message(root: &Element, part: &str) -> Option<String> {
    let old = match &root.action {
        RebaseAction::Reword(message) => message,
        _ => root.entry.message.as_ref()?,
    };
    let text = without_autosquash_subject(part);
    if text.trim().is_empty() {
        return None;
    }
    let new = match autosquash(part)?.0 {
        "squash" => format!("{old}{SEPARATOR}{text}"),
        "amend" => text.to_owned(),
        _ => return None,
    };
    (new != *old).then_some(new)
}

/// The commits in groups, each with the ones that are for it by their messages, as `git rebase --autosquash` arranges them: a message
/// names the subject of an earlier commit, its start, or the commit's hash.
fn arranged(commits: &[Commit]) -> Vec<Vec<usize>> {
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (index, commit) in commits.iter().enumerate() {
        let mut target = autosquash_target(&commit.message);
        // `fixup! fixup! Subject` is for the same commit as `fixup! Subject`.
        while let Some(next) = target.and_then(autosquash_target) {
            target = Some(next);
        }
        let is_hash = |target: &str| target.len() >= 4 && target.bytes().all(|byte| byte.is_ascii_hexdigit());
        let earlier = |is: &dyn Fn(&Commit, &str) -> bool| target.and_then(|target| commits[..index].iter().position(|it| is(it, target)));
        let found = earlier(&|it, target| it.subject == target)
            .or_else(|| earlier(&|it, target| is_hash(target) && it.hash.starts_with(target)))
            .or_else(|| earlier(&|it, target| it.subject.starts_with(target)));
        match found.and_then(|found| groups.iter_mut().find(|group| group.contains(&found))) {
            Some(group) => group.push(index),
            None => groups.push(vec![index]),
        }
    }
    groups
}

/// The list that the dialog changes, with its earlier states (`GitRebaseCommitsTableModel`).
pub(crate) struct TodoList {
    initial: TodoModel,
    model: TodoModel,
    states: Vec<TodoModel>,
    current: usize,
}

impl TodoList {
    pub fn new(model: TodoModel) -> Self {
        Self { initial: model.clone(), states: vec![model.clone()], model, current: 0 }
    }

    pub fn model(&self) -> &TodoModel {
        &self.model
    }

    /// `updateModel`.
    pub fn update<R>(&mut self, change: impl FnOnce(&mut TodoModel) -> R) -> R {
        let result = change(&mut self.model);
        self.save();
        result
    }

    /// `resetEntries`, which can be undone, too.
    pub fn reset(&mut self) {
        self.model = self.initial.clone();
        self.save();
    }

    fn save(&mut self) {
        self.states.truncate(self.current + 1);
        self.states.push(self.model.clone());
        if self.states.len() > MOST_STATES {
            self.states.remove(0);
        }
        self.current = self.states.len() - 1;
    }

    pub fn undo(&mut self) -> bool {
        let can = self.current > 0;
        self.go_to(self.current.saturating_sub(1));
        can
    }

    pub fn redo(&mut self) -> bool {
        let can = self.current + 1 < self.states.len();
        self.go_to((self.current + 1).min(self.states.len() - 1));
        can
    }

    fn go_to(&mut self, state: usize) {
        self.current = state;
        self.model = self.states[state].clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(message: &str) -> Commit {
        let subject = message.lines().next().unwrap_or_default().to_owned();
        Commit {
            hash: format!("{subject:0<8}"),
            parents: Vec::new(),
            author: String::new(),
            author_email: String::new(),
            author_time: 0,
            committer: String::new(),
            committer_email: String::new(),
            commit_time: 0,
            subject,
            message: message.to_owned(),
        }
    }

    /// The commits "a", "b" and so on.
    fn model(count: u8) -> TodoModel {
        let commits: Vec<Commit> = (b'a'..b'a' + count).map(|name| commit(&char::from(name).to_string())).collect();
        TodoModel::new(&commits, false, &[])
    }

    /// The lines in their order, each with its state: `.` for a commit of its own, `>` for one that goes into another, `-` for a
    /// dropped one, `!` for a stop, `@` for a branch, or the new message.
    fn shown(model: &TodoModel) -> String {
        let line = |element: &Element| {
            let name = element.entry.message.as_deref().and_then(|message| message.lines().next()).unwrap_or(&element.entry.commit);
            match &element.action {
                RebaseAction::Pick => format!("{name}."),
                RebaseAction::Fixup => format!("{name}>"),
                RebaseAction::Drop => format!("{name}-"),
                RebaseAction::Edit => format!("{name}!"),
                RebaseAction::UpdateRef => format!("{name}@"),
                RebaseAction::Reword(message) => format!("{name}={}", message.replace('\n', "/")),
            }
        };
        model.elements().iter().map(line).collect::<Vec<_>>().join(" ")
    }

    fn after(count: u8, change: impl FnOnce(&mut TodoModel)) -> String {
        let mut model = model(count);
        change(&mut model);
        shown(&model)
    }

    #[test]
    fn commits_go_into_others() {
        assert_eq!(after(4, |model| assert_eq!(model.unite(&[0, 2]), 0)), "a. c> b. d.");
        assert_eq!(after(4, |model| assert_eq!(model.unite(&[1, 2, 3]), 1)), "a. b. c> d>");
        // Into the one that the first goes into, with all that goes into the others.
        let two_groups = |model: &mut TodoModel| {
            model.unite(&[0, 1]);
            model.unite(&[3, 4]);
        };
        assert_eq!(
            after(6, |model| {
                two_groups(model);
                assert_eq!(model.unite(&[1, 3, 5]), 0);
            }),
            "a. b> d> e> f> c."
        );
        let mut model = model(6);
        two_groups(&mut model);
        assert!(model.can_unite(&[1, 2]) && !model.can_unite(&[0, 1]) && !model.can_unite(&[2]) && model.can_unite(&[1, 4]));
        assert_eq!([model.is_root(0), model.is_root(1), model.is_root(2), model.is_root(3)], [true, false, false, true]);
        assert!(!model.can_reword(1) && model.can_reword(0));
    }

    #[test]
    fn a_single_commit_goes_into_the_one_above() {
        let mut model = model(4);
        assert_eq!(model.to_unite(&[0]), None);
        assert_eq!(model.to_unite(&[2]), Some(vec![1, 2]));
        model.drop(&[1]);
        assert_eq!(model.to_unite(&[2]), Some(vec![0, 2]));
        model.unite(&[0, 2]);
        assert_eq!(shown(&model), "a. c> b- d.");
        // It is there already.
        assert_eq!(model.to_unite(&[1]), None);
        assert_eq!(model.to_unite(&[2]), Some(vec![0, 2]));
        assert_eq!(model.to_unite(&[0, 3]), Some(vec![0, 3]));
        // A dropped commit that others go into stays.
        model.unite(&[2, 3]);
        assert_eq!(shown(&model), "a. c> b. d>");
    }

    #[test]
    fn parts_leave_their_group() {
        let grouped = |change: &dyn Fn(&mut TodoModel)| {
            after(5, |model| {
                model.unite(&[0, 1, 2, 3]);
                change(model);
            })
        };
        assert_eq!(grouped(&|_| {}), "a. b> c> d> e.");
        assert_eq!(grouped(&|model| model.pick(&[1])), "a. c> d> b. e.");
        assert_eq!(grouped(&|model| model.edit(&[1, 2])), "a. d> b! c! e.");
        assert_eq!(grouped(&|model| model.drop(&[2])), "a. b> d> c- e.");
        assert_eq!(grouped(&|model| model.drop(&[0])), "a- b- c- d- e.");
        assert_eq!(grouped(&|model| model.drop(&[1, 2, 3, 4])), "a. b- c- d- e-");
        assert_eq!(grouped(&|model| model.edit(&[0])), "a! b> c> d> e.");
    }

    #[test]
    fn lines_move() {
        assert_eq!(after(3, |model| model.exchange(0, 1)), "b. a. c.");
        assert_eq!(after(4, |model| model.exchange(3, 0)), "d. a. b. c.");
        let grouped = |old, new| {
            after(5, |model| {
                model.unite(&[1, 2, 3]);
                model.exchange(old, new);
            })
        };
        assert_eq!(grouped(1, 0), "b. c> d> a. e.");
        assert_eq!(grouped(1, 2), "a. e. b. c> d>");
        // Between the lines of a group a commit goes into it.
        assert_eq!(grouped(0, 1), "b. a> c> d> e.");
        assert_eq!(grouped(4, 3), "a. b. c> e> d>");
        // A part moves in its group, and out of it.
        assert_eq!(grouped(2, 3), "a. b. d> c> e.");
        assert_eq!(grouped(3, 2), "a. b. d> c> e.");
        assert_eq!(grouped(2, 1), "a. c. b. d> e.");
        assert_eq!(grouped(3, 4), "a. b. c> e. d.");
    }

    #[test]
    fn the_messages_of_squashed_commits_are_put_together() {
        assert_eq!(squashed_message(&["two\n\nmore", "one"]), "two\n\nmore\n\n\none");
        assert_eq!(squashed_message(&["one", "one"]), "one");
        // What goes into one of them says only what is new.
        assert_eq!(squashed_message(&["fixup! one", "squash! one\n\nalso this\n", "one"]), "also this\n\n\none");
        assert_eq!(squashed_message(&["fixup! zero", "one"]), "fixup! zero\n\n\none");
        assert_eq!(squashed_message(&["fixup! fixup! one", "one"]), "fixup! fixup! one\n\n\none");
    }

    #[test]
    fn messages_are_put_together() {
        let commits = ["one\n\nbody", "two", "fixup! one\n\nmore", "three"].map(commit);
        let mut model = TodoModel::new(&commits, false, &[]);
        assert_eq!(model.squash(&[0, 2]), 0);
        assert_eq!(model.message(0), Some("one\n\nbody\n\n\nmore"));
        // What is added later comes after the message as it is now.
        model.reword(0, "changed".into());
        assert_eq!(model.squash(&[0, 3]), 0);
        assert_eq!(model.message(0), Some("changed\n\n\nthree"));
        assert_eq!(shown(&model), "one=changed///three fixup! one> three> two.");
        model.pick(&[0]);
        assert_eq!(model.message(0), Some("one\n\nbody"));
    }

    #[test]
    fn commits_start_where_their_messages_say() {
        let messages =
            ["first thing", "other", "fixup! first thing", "squash! oth\n\ntext", "amend! fixup! first thing\n\nnew", "squash! gone"];
        let commits = messages.map(commit);
        assert_eq!(shown(&TodoModel::new(&commits, false, &[])).matches('.').count(), 6);
        let model = TodoModel::new(&commits, true, &[]);
        assert_eq!(
            shown(&model),
            "first thing=new fixup! first thing> amend! fixup! first thing> other=other///text squash! oth> squash! gone."
        );
        let mut by_hash = [commit("some"), commit("fixup! abcdef")];
        by_hash[0].hash = "abcdef1234".into();
        assert_eq!(shown(&TodoModel::new(&by_hash, true, &[])), "some. fixup! abcdef>");
    }

    #[test]
    fn branches_stay_out_of_groups() {
        let commits = ["a", "b", "c", "d"].map(commit);
        let branches = [("refs/heads/x".to_owned(), commits[1].hash.clone())];
        let new = || TodoModel::new(&commits, false, &branches);
        assert_eq!(shown(&new()), "a. b. refs/heads/x@ c. d.");
        assert!(!new().can_pick(&[2]) && !new().can_reword(2) && !new().can_unite(&[1, 2]) && !new().can_drop(&[2]));
        assert_eq!(new().to_unite(&[2]), None);
        // Over a branch, commits go into the one above it.
        assert_eq!(new().to_unite(&[3]), Some(vec![1, 3]));
        let mut model = new();
        model.drop(&[1, 2, 3]);
        assert_eq!(shown(&model), "a. b- refs/heads/x@ c- d.");
        let mut model = new();
        model.unite(&[0, 1]);
        model.exchange(2, 1);
        assert_eq!(shown(&model), "refs/heads/x@ a. b> c. d.");
        model.exchange(0, 1);
        assert_eq!(shown(&model), "a. b> refs/heads/x@ c. d.");
        assert_eq!(model.entries()[2], RebaseEntry { commit: "refs/heads/x".into(), action: RebaseAction::UpdateRef });
    }

    #[test]
    fn earlier_states_come_back() {
        let mut list = TodoList::new(model(3));
        assert!(!list.undo() && !list.redo());
        list.update(|model| model.drop(&[0]));
        list.update(|model| model.exchange(0, 1));
        assert_eq!(shown(list.model()), "b. a- c.");
        assert!(list.undo());
        assert_eq!(shown(list.model()), "a- b. c.");
        assert!(list.redo() && list.undo() && list.undo());
        assert_eq!(shown(list.model()), "a. b. c.");
        // Another change forgets what was undone.
        list.update(|model| model.edit(&[2]));
        assert!(!list.redo());
        list.reset();
        assert_eq!(shown(list.model()), "a. b. c.");
        assert!(list.undo());
        assert_eq!(shown(list.model()), "a. b. c!");
        for _ in 0..12 {
            list.update(|model| model.exchange(0, 1));
        }
        assert_eq!(std::iter::from_fn(|| list.undo().then_some(())).count(), MOST_STATES - 1);
    }
}
