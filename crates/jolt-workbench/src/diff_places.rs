// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/diff-impl/src/com/intellij/diff/impl/CacheDiffRequestProcessor.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/FocusTrackerSupport.java
// - platform/diff-impl/src/com/intellij/diff/tools/util/base/InitialScrollPositionSupport.java

//! What a comparison of several files keeps when it goes from one to another: the place each was left at, which it
//! opens at again, and the side that had the focus.

use gpui::{App, Entity};

use crate::change_diff::ChangeRequest;
use crate::clipboard_diff::ClipboardDiff;
use crate::diff_viewer::{Start, VisiblePositions};

/// How many files' places are kept (`CacheDiffRequestProcessor.myRequestCache`: five hard and five soft references).
const KEPT: usize = 10;

#[derive(Default)]
pub(crate) struct DiffPlaces {
    shown: Option<ChangeRequest>,
    /// The places of the files left, the last one at the end.
    left: Vec<(ChangeRequest, VisiblePositions)>,
    /// The side focused last (`DiffUserDataKeys.PREFERRED_FOCUS_SIDE`); a file with one side doesn't change it.
    side: Option<usize>,
}

impl DiffPlaces {
    /// Another file takes the shown one's place (`updateContextHints`).
    pub fn leave(&mut self, diff: &Entity<ClipboardDiff>, cx: &App) {
        let viewer = diff.read(cx).viewer().read(cx);
        if !viewer.is_one_sided() {
            self.side = Some(viewer.current_side());
        }
        if let Some(request) = self.shown.take() {
            self.keep(request, viewer.visible_positions(cx));
        }
    }

    /// Whether the comparison there is now is of `request`.
    pub fn shows(&self, request: &ChangeRequest) -> bool {
        self.shown.as_ref().is_some_and(|shown| shown.is_same_change(request))
    }

    fn keep(&mut self, request: ChangeRequest, positions: VisiblePositions) {
        self.left.retain(|(left, _)| !left.is_same_change(&request));
        self.left.push((request, positions));
        if self.left.len() > KEPT {
            self.left.remove(0);
        }
    }

    /// `diff` shows `request` now (`processContextHints`): from `start` if there is one, else where it was left.
    pub fn enter(&mut self, request: ChangeRequest, start: Option<Start>, diff: &Entity<ClipboardDiff>, cx: &mut App) {
        let left = self.left.iter().find(|(left, _)| left.is_same_change(&request));
        let start = start.or_else(|| left.map(|(_, positions)| Start::Positions(*positions)));
        let side = self.side;
        self.shown = Some(request);
        diff.read(cx).viewer().clone().update(cx, |viewer, _| {
            if let Some(side) = side {
                viewer.set_current_side(side);
            }
            if let Some(start) = start {
                viewer.start_at(start);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_places_of_the_last_files() {
        let request = |name: &str| ChangeRequest { after: Some((crate::change_diff::Revision::Local, name.into())), ..Default::default() };
        let mut places = DiffPlaces::default();
        for index in 0..12 {
            places.keep(request(&index.to_string()), VisiblePositions::default());
        }
        // One left again is the last one, included in the commit or not.
        places.keep(ChangeRequest { included: Some(true), ..request("5") }, VisiblePositions::default());
        let names: Vec<_> = places.left.iter().map(|(left, _)| left.local_path().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["2", "3", "4", "6", "7", "8", "9", "10", "11", "5"]);
    }
}
