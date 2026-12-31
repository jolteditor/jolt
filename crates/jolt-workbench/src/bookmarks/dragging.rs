// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/bookmarks/src/com/intellij/ide/bookmark/ui/DragAndDropHandler.kt.

//! Dragging bookmarks and lists in the Bookmarks tool window, and files onto it.

use std::collections::HashSet;

use gpui::App;
use jolt_ui::DropPlace;
use jolt_ui::tree::{AtRow, DraggedOver, Dragging, FilesDrop, TreeDrop};
use jolt_util::machine_path::MachinePath;

use super::model::{Bookmark, GroupId, Occurrence};
use super::tree::{NodeId, Rows};

use crate::files;

/// What a drag of rows is about.
enum Attached {
    Bookmarks(Vec<Occurrence>),
    Groups(Vec<GroupId>),
}

impl Attached {
    /// `createBean`: only bookmarks, or only lists.
    fn new(nodes: &[NodeId], groups_lines: bool) -> Option<Self> {
        let mut bookmarks: Vec<_> = nodes.iter().filter_map(NodeId::occurrence).collect();
        if bookmarks.is_empty() {
            let groups: Vec<_> = nodes.iter().filter(|id| matches!(id, NodeId::Group(_))).map(NodeId::group).collect();
            return (!groups.is_empty() && groups.len() == nodes.len()).then_some(Self::Groups(groups));
        }
        if bookmarks.len() != nodes.len() {
            return None;
        }
        let lines = bookmarks.iter().filter(|one| one.bookmark.is_line()).count();
        if groups_lines && lines > 0 {
            let mut files: HashSet<&MachinePath> =
                bookmarks.iter().filter(|one| one.bookmark.is_line()).map(|one| one.bookmark.path()).collect();
            if lines < bookmarks.len() {
                for one in &bookmarks {
                    if let Bookmark::File(path) = &one.bookmark {
                        files.remove(path.as_path());
                    }
                }
                if !files.is_empty() {
                    // Not lines without their file.
                    return None;
                }
                bookmarks.retain(|one| !one.bookmark.is_line());
            } else if files.len() != 1 {
                // Not lines of several files.
                return None;
            }
        }
        Some(Self::Bookmarks(bookmarks))
    }
}

pub(super) fn dragging(rows: &Rows) -> Dragging<NodeId> {
    let (dragged, over) = (rows.clone(), rows.clone());
    Dragging::between(
        move |nodes, cx| Attached::new(&nodes.cloned().collect::<Vec<_>>(), dragged.groups_lines(cx)).is_some(),
        move |what, target, at, cx| place(&over, what, target, at, cx),
    )
}

/// `tryDrop` with `updateOnly`: where the drag would drop at the row `target`.
fn place(rows: &Rows, what: DraggedOver<NodeId>, target: &NodeId, at: AtRow, cx: &App) -> Option<DropPlace> {
    let model = rows.manager.read(cx).bookmarks();
    let above = at.above_middle;
    let beside = if above { DropPlace::Above } else { DropPlace::Below };
    let list = match target {
        NodeId::Group(group) if at.strict => Some(*group),
        _ => None,
    };
    match what {
        DraggedOver::Rows(nodes) => match (Attached::new(nodes, rows.groups_lines(cx))?, list, target) {
            (Attached::Bookmarks(dragged), Some(list), _) => model.can_drag_into(list, &dragged).then_some(DropPlace::On),
            (Attached::Bookmarks(dragged), None, target) => model.can_drag(above, &target.occurrence()?, &dragged).then_some(beside),
            (Attached::Groups(dragged), _, NodeId::Group(target)) => model.can_drag_groups(above, *target, &dragged).then_some(beside),
            _ => None,
        },
        DraggedOver::Files(None) => Some(DropPlace::On),
        DraggedOver::Files(Some([])) => None,
        DraggedOver::Files(Some(files)) => {
            if let Some(list) = list {
                return model.can_add_files(list, files).then_some(DropPlace::On);
            }
            let NodeId::Bookmark(group, bookmark) = target else { return None };
            // `node.parent?.value is BookmarkGroup`.
            let is_in_list = match bookmark {
                _ if !rows.groups_lines(cx) => true,
                Bookmark::File(_) => true,
                Bookmark::Line(_) => false,
                Bookmark::Invalid(invalid) => !files::exists(&invalid.path, cx),
            };
            (is_in_list && model.can_add_files(*group, files)).then_some(beside)
        }
    }
}

pub(super) fn dropped(rows: &Rows, drop: &TreeDrop<NodeId>, cx: &mut App) {
    let Some(attached) = Attached::new(&drop.sources, rows.groups_lines(cx)) else { return };
    let above = drop.place == DropPlace::Above;
    rows.manager.update(cx, |manager, cx| {
        manager.change(cx, |model| match (attached, &drop.target) {
            (Attached::Bookmarks(dragged), NodeId::Group(group)) => model.drag_into(*group, &dragged),
            (Attached::Bookmarks(dragged), target) => target.occurrence().is_some_and(|target| model.drag(above, &target, &dragged)),
            (Attached::Groups(dragged), NodeId::Group(target)) => model.drag_groups(above, *target, &dragged),
            _ => false,
        })
    });
}

pub(super) fn files_dropped(rows: &Rows, drop: &FilesDrop<NodeId>, cx: &mut App) {
    rows.manager.update(cx, |manager, cx| {
        manager.change(cx, |model| match (&drop.target, drop.place) {
            (NodeId::Group(group), _) => model.add_files(*group, None, &drop.paths),
            (NodeId::Bookmark(group, bookmark), place) => model.add_files(*group, Some((place == DropPlace::Above, bookmark)), &drop.paths),
            _ => false,
        })
    });
}
