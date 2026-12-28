// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/AbstractSelectFilesDialog.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/SelectFilesDialog.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/SelectFilePathsDialog.java

//! The dialog that asks which of several files to do something with: a changes tree with check boxes, all of them checked at first.

use std::path::{Path, PathBuf};

use gpui::{App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, IntoElement, Render, Window};
use jolt_ui::action_toolbar::ActionToolbar;

use crate::changes_tree::{ChangesTree, ChangesTreeOptions, Inclusion, TreeKind, browser_panel};
use crate::project_view::file_icon_for;
use crate::stage_tree::{self, Kind, Place};

/// `createActionToolbar`'s place.
const TOOLBAR: &str = "VcsSelectFilesDialog";

pub(crate) struct SelectFilesDialog {
    /// By path from the folder that all are in.
    files: Vec<PathBuf>,
    included: Inclusion,
    tree: Entity<ChangesTree>,
}

impl SelectFilesDialog {
    /// Over files by their path from `root`: the repository's folder, or one that several repositories are in. Their `kind` tells
    /// how they look.
    pub fn new(kind: Kind, files: Vec<PathBuf>, root: &Path, project: &Path, cx: &mut Context<Self>) -> Self {
        let included = Inclusion::default();
        for file in &files {
            included.borrow_mut().set(file, true);
        }
        let options = ChangesTreeOptions {
            kind: TreeKind::Browser,
            project: project.to_owned(),
            icon: file_icon_for,
            inclusion: Some(included.clone()),
            actions: &[],
            opens: false,
        };
        let tree = cx.new(|cx| ChangesTree::new(options, cx));
        tree.update(cx, |tree, cx| {
            let shown = files.clone();
            tree.set_nodes(Place::new(root, project), move |place, grouping| stage_tree::plain_files(kind, &shown, place, grouping), cx);
            tree.reset_state(cx);
        });
        Self { files, included, tree }
    }

    pub fn tree_focus(&self, cx: &App) -> FocusHandle {
        self.tree.focus_handle(cx)
    }

    /// The checked files, in the order they were given.
    pub fn chosen(&self) -> Vec<PathBuf> {
        let included = self.included.borrow();
        self.files.iter().filter(|file| included.contains(file)).cloned().collect()
    }
}

impl Render for SelectFilesDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        browser_panel(ActionToolbar::new("select-files-toolbar"), &self.tree, Some(TOOLBAR), window, cx)
    }
}
