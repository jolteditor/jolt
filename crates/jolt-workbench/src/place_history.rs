// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/history/WorkspaceDocumentHistory.kt
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/text/TextEditorState.java (canBeMergedWith)

//! The places that Back, Forward, Last Edit Location and Next Edit Location go to.

use jolt_editor::ViewState;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

/// `editor.navigation.history.stack.size`.
const QUEUE_LIMIT: usize = 150;
/// `TextEditorState.MIN_CHANGE_DISTANCE`: places nearer than this many lines are one.
const MIN_CHANGE_DISTANCE: usize = 4;

/// A caret's place in a file (`HistoryPlaceInfo`). Its lines and columns aren't moved by later edits.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct Place {
    pub path: MachinePathBuf,
    pub line: usize,
    pub column: usize,
    /// When it was noted, in seconds (`getTimeStamp`).
    #[serde(default)]
    pub time: Option<i64>,
    /// All the carets and how far the view was scrolled (`getNavigationState`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<ViewState>,
}

/// Whatever the time and the view.
impl PartialEq for Place {
    fn eq(&self, other: &Self) -> bool {
        (&self.path, self.line, self.column) == (&other.path, other.line, other.column)
    }
}

impl Place {
    /// The place, noted now.
    pub fn new(path: MachinePathBuf, line: usize, column: usize) -> Self {
        Self { path, line, column, time: Some(chrono::Local::now().timestamp()), view: None }
    }

    /// Where `view` shows the file, noted now.
    pub fn of(path: MachinePathBuf, view: ViewState) -> Self {
        let (line, column) = view.caret();
        Self { view: Some(view), ..Self::new(path, line, column) }
    }

    pub fn is_same(&self, other: &Place) -> bool {
        let is_near = match (&self.view, &other.view) {
            (Some(view), Some(other)) => view.is_near(other, MIN_CHANGE_DISTANCE),
            _ => self.line.abs_diff(other.line) < MIN_CHANGE_DISTANCE,
        };
        self.path == other.path && is_near
    }
}

#[derive(Default)]
pub(crate) struct PlaceHistory {
    back: Vec<Place>,
    forward: Vec<Place>,
    changes: Vec<Place>,
    /// Where Last and Next Edit Location are in `changes` (`currentIndex`).
    index: usize,
    /// The place that one of them went to: a caret there hasn't moved away.
    arrived: Option<Place>,
}

/// `putLastOrMerge`.
fn put_last(places: &mut Vec<Place>, place: Place) {
    places.pop_if(|last| last.is_same(&place));
    places.push(place);
    if places.len() > QUEUE_LIMIT {
        places.remove(0);
    }
}

impl PlaceHistory {
    pub fn is_back_available(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn is_forward_available(&self) -> bool {
        !self.forward.is_empty()
    }

    pub fn is_previous_change_available(&self) -> bool {
        self.index > 0
    }

    pub fn is_next_change_available(&self) -> bool {
        self.index < self.changes.len()
    }

    /// The places Back goes to, the last one first.
    pub fn back_places(&self) -> impl Iterator<Item = &Place> {
        self.back.iter().rev()
    }

    /// The places edited, the last one first.
    pub fn change_places(&self) -> impl Iterator<Item = &Place> {
        self.changes.iter().rev()
    }

    /// Takes away the places that count as `place` (`RecentLocationsDataModel.removeItems`).
    pub fn remove(&mut self, place: &Place, changed: bool) {
        if changed {
            self.index -= self.changes[..self.index].iter().filter(|other| other.is_same(place)).count();
            self.changes.retain(|other| !other.is_same(place));
        } else {
            self.back.retain(|other| !other.is_same(place));
        }
    }

    /// Takes the places Back goes to, the last one first.
    pub fn restore(&mut self, back: Vec<Place>) {
        self.back = back;
        self.back.reverse();
    }

    /// The caret left `place` for another (`commitBackPlace`).
    pub fn left(&mut self, place: Place) {
        put_last(&mut self.back, place);
        self.forward.clear();
    }

    /// The place to go back to from `current`.
    pub fn go_back(&mut self, current: Option<Place>) -> Option<Place> {
        // IntelliJ notes a place only once the caret has moved away from it.
        while self.back.pop_if(|last| Some(&*last) == current.as_ref()).is_some() {}
        let target = self.back.pop()?;
        self.forward.extend(current);
        Some(target)
    }

    /// The place to go forward to from `current` (`getTargetForwardInfo`).
    pub fn go_forward(&mut self, current: Option<Place>) -> Option<Place> {
        let mut target = self.forward.pop()?;
        while current.as_ref().is_some_and(|current| current.is_same(&target)) {
            let Some(next) = self.forward.pop() else { break };
            target = next;
        }
        if let Some(current) = current {
            put_last(&mut self.back, current);
        }
        Some(target)
    }

    /// The text changed, which left the caret at `place` (`setCurrentChangePlace`).
    pub fn changed(&mut self, place: Place) {
        put_last(&mut self.changes, place);
        self.arrived = None;
        self.index = self.changes.len();
    }

    /// The caret went to another line, at `place`: Last Edit Location starts again from the last.
    pub fn moved(&mut self, place: &Place) {
        if self.arrived.as_ref() != Some(place) {
            self.arrived = None;
            self.index = self.changes.len();
        }
    }

    /// `navigatePreviousChange` and `navigateNextChange`: the change to go to from `current`.
    pub fn go_to_change(&mut self, next: bool, current: Option<&Place>) -> Option<Place> {
        let is_other = |place: &Place| current.is_none_or(|current| !current.is_same(place));
        let found = if next {
            (self.index..self.changes.len()).find(|&index| is_other(&self.changes[index]))?
        } else {
            (0..self.index).rev().find(|&index| is_other(&self.changes[index]))?
        };
        self.index = if next { found + 1 } else { found };
        self.arrived = Some(self.changes[found].clone());
        self.arrived.clone()
    }

    /// Drops the places in files that are gone (`removeInvalidFilesFromStacks`).
    pub fn retain(&mut self, exists: impl Fn(&MachinePath) -> bool) {
        self.back.retain(|place| exists(&place.path));
        self.forward.retain(|place| exists(&place.path));
        let changes = self.changes.len();
        self.changes.retain(|place| exists(&place.path));
        if self.changes.len() != changes {
            self.index = self.changes.len();
        }
    }

    /// The paths of all the places.
    pub fn paths(&mut self) -> impl Iterator<Item = &mut MachinePathBuf> {
        self.back.iter_mut().chain(&mut self.forward).chain(&mut self.changes).chain(&mut self.arrived).map(|place| &mut place.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: usize) -> Place {
        Place { path: "a.rs".into(), line, column: 0, time: None, view: None }
    }

    #[test]
    fn back_and_forward() {
        let mut history = PlaceHistory::default();
        history.left(at(0));
        history.left(at(2));
        history.left(at(50));
        // Lines 0 and 2 are one place.
        assert_eq!(history.go_back(Some(at(100))), Some(at(50)));
        assert_eq!(history.go_back(Some(at(50))), Some(at(2)));
        assert_eq!(history.go_back(Some(at(2))), None);
        assert_eq!(history.go_forward(Some(at(2))), Some(at(50)));
        assert_eq!(history.go_forward(Some(at(50))), Some(at(100)));
        assert!(!history.is_forward_available());
        assert_eq!(history.go_back(Some(at(100))), Some(at(50)));
        history.left(at(50));
        assert!(!history.is_forward_available());
    }

    #[test]
    fn places_are_removed_with_their_like() {
        let mut history = PlaceHistory::default();
        for line in [10, 40, 11, 80] {
            history.left(at(line));
            history.changed(at(line));
        }
        history.go_to_change(false, None);
        history.remove(&at(10), false);
        assert_eq!(history.back_places().cloned().collect::<Vec<_>>(), [at(80), at(40)]);
        history.remove(&at(10), true);
        assert_eq!(history.change_places().cloned().collect::<Vec<_>>(), [at(80), at(40)]);
        assert_eq!(history.index, 1);
    }

    #[test]
    fn changes() {
        let mut history = PlaceHistory::default();
        for line in [10, 11, 40, 80] {
            history.changed(at(line));
        }
        assert!(!history.is_next_change_available());
        // The caret is still at the last change.
        assert_eq!(history.go_to_change(false, Some(&at(80))), Some(at(40)));
        history.moved(&at(40));
        assert_eq!(history.go_to_change(false, Some(&at(40))), Some(at(11)));
        assert!(!history.is_previous_change_available());
        assert_eq!(history.go_to_change(true, Some(&at(11))), Some(at(40)));
        // Moving away starts again.
        history.moved(&at(41));
        assert!(!history.is_next_change_available());
        assert_eq!(history.go_to_change(false, Some(&at(41))), Some(at(80)));
        history.retain(|_| false);
        assert!(!history.is_previous_change_available());
    }
}
