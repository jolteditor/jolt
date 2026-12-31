// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/PartiallyExcludedFilesStateHolder.kt.

//! Keeps the boxes of the changes tree and the changes that are included of each open file the same.

use std::collections::{HashMap, HashSet};

use gpui::{Context, Entity};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::CommitView;
use crate::partial_changes::{FileInclusion, PartialChanges};

impl CommitView {
    fn partial_changes(&self, cx: &Context<Self>) -> Option<Entity<PartialChanges>> {
        Some(self.editors.upgrade()?.read(cx).partial_changes().clone())
    }

    fn absolute_paths<'a>(&self, paths: impl IntoIterator<Item = &'a MachinePathBuf>) -> HashSet<MachinePathBuf> {
        paths.into_iter().map(|path| self.absolute(path)).collect()
    }

    /// Boxes of the tree were clicked (`setIncludedElements`).
    pub(super) fn include_as_chosen(&mut self, cx: &mut Context<Self>) {
        let Some(changes) = self.partial_changes(cx) else { return };
        let (files, partly) = {
            let included = self.included.borrow();
            (self.absolute_paths(included.files()), self.absolute_paths(included.partly()))
        };
        changes.update(cx, |changes, cx| changes.choose(files, &partly, cx));
    }

    /// The files' own changes, or which of them are included, are others now (`updateExclusionStates`).
    pub(super) fn follow_partial_changes(&mut self, cx: &mut Context<Self>) {
        let Some(changes) = self.partial_changes(cx).filter(|_| !self.staging) else { return };
        let before = self.included.borrow().clone();
        {
            let (changes, mut included) = (changes.read(cx), self.included.borrow_mut());
            for change in &self.status.changes {
                let Some(tracker) = changes.tracker(&self.absolute(MachinePath::new(&change.path))) else { continue };
                match tracker.inclusion() {
                    FileInclusion::NoChanges => {}
                    FileInclusion::All => included.set(MachinePath::new(&change.path), true),
                    FileInclusion::None => included.set(MachinePath::new(&change.path), false),
                    FileInclusion::Partly => included.set_partly(MachinePath::new(&change.path), tracker.count()),
                }
            }
        }
        if *self.included.borrow() == before {
            return;
        }
        let files = self.absolute_paths(self.included.borrow().files());
        changes.update(cx, |changes, _| changes.set_included(files));
        self.nothing_missing(cx);
        self.changes_tree.update(cx, |_, cx| cx.notify());
        self.update_preview(true, cx);
        cx.notify();
    }

    /// The files were read again: those that don't change any more aren't included, and those that aren't open have no changes of
    /// their own.
    pub(super) fn release_partial_changes(&mut self, cx: &mut Context<Self>) {
        let Some(editors) = self.editors.upgrade() else { return };
        let files = self.absolute_paths(self.included.borrow().files());
        let open: HashSet<MachinePathBuf> = editors.read(cx).document_paths().into_iter().collect();
        editors.read(cx).partial_changes().clone().update(cx, |changes, _| {
            changes.set_included(files);
            changes.release(|path| open.contains(path));
        });
        self.follow_partial_changes(cx);
    }
}

/// The files that changed before and still do, but were renamed from another file than then, or from none.
pub(super) fn renamed_otherwise(before: &jolt_git::Status, now: &jolt_git::Status) -> Vec<MachinePathBuf> {
    let old: HashMap<_, _> = before.changes.iter().map(|change| (&change.path, &change.old_path)).collect();
    let is_other = |change: &&jolt_git::Change| old.get(&change.path).is_some_and(|old_path| **old_path != change.old_path);
    now.changes.iter().filter(is_other).map(|change| change.path.clone().into()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_another_change_once_its_rename_is_committed() {
        let status = |changes: &[(&str, Option<&str>)]| jolt_git::Status {
            changes: changes
                .iter()
                .map(|(path, old_path)| jolt_git::Change {
                    path: path.into(),
                    status: jolt_git::FileStatus::Modified,
                    old_path: old_path.map(Into::into),
                })
                .collect(),
            ..Default::default()
        };
        let before = status(&[("new", Some("old")), ("same", None), ("moved", Some("from"))]);
        let now = status(&[("new", None), ("same", None), ("moved", Some("from")), ("other", None)]);
        assert_eq!(renamed_otherwise(&before, &now), [MachinePathBuf::from("new")]);
    }
}
