// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/AbstractSelectFilesDialog.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/SelectFilesDialog.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/SelectFilePathsDialog.java

//! The dialog that asks which of several files to do something with: a changes tree with check boxes, all of them checked at first.

use std::path::{Path, PathBuf};

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, IntoElement, ParentElement as _, Render, Size, Styled as _, Window,
    div, px, size,
};
use jolt_ui::action_toolbar::ActionToolbar;
use jolt_ui::multi_line_label::MultiLineLabel;

use crate::changes_tree::{ChangesTree, ChangesTreeOptions, Inclusion, TreeKind, browser_panel};
use crate::project_view::file_icon_for;
use crate::stage_tree::{self, Kind, Place};

/// `createActionToolbar`'s place.
const TOOLBAR: &str = "VcsSelectFilesDialog";
/// The prompt's border (`createNorthPanel`), at its top and bottom and at its sides.
const PROMPT_INSETS: (f32, f32) = (5., 1.);

pub(crate) struct SelectFilesDialog {
    /// By path from the folder that all are in.
    files: Vec<PathBuf>,
    included: Inclusion,
    tree: Entity<ChangesTree>,
    prompt: Option<MultiLineLabel>,
}

/// A tree of files by their path from `root` (`AsyncChangesTreeImpl`), with check boxes for what is `included`, if they are given.
pub(crate) fn files_tree(
    kind: Kind,
    files: Vec<PathBuf>,
    root: &Path,
    project: &Path,
    included: Option<Inclusion>,
    cx: &mut App,
) -> Entity<ChangesTree> {
    let options = ChangesTreeOptions {
        kind: TreeKind::Browser,
        project: project.to_owned(),
        icon: file_icon_for,
        inclusion: included,
        actions: &[],
        opens: false,
    };
    let tree = cx.new(|cx| ChangesTree::new(options, cx));
    tree.update(cx, |tree, cx| {
        tree.set_nodes(Place::new(root, project), move |place, grouping| stage_tree::plain_files(kind, &files, place, grouping), cx);
        tree.reset_state(cx);
    });
    tree
}

impl SelectFilesDialog {
    /// Over files by their path from `root`: the repository's folder, or one that several repositories are in. Their `kind` tells
    /// how they look.
    pub fn new(kind: Kind, files: Vec<PathBuf>, root: &Path, project: &Path, cx: &mut Context<Self>) -> Self {
        let included = Inclusion::default();
        for file in &files {
            included.borrow_mut().set(file, true);
        }
        let tree = files_tree(kind, files.clone(), root, project, Some(included.clone()), cx);
        Self { files, included, tree, prompt: None }
    }

    /// Has a text over it.
    pub fn prompt(mut self, prompt: &str) -> Self {
        self.prompt = Some(MultiLineLabel::new(prompt));
        self
    }

    /// The room that the text wants (`createNorthPanel`).
    pub fn north_size(&self, window: &Window, cx: &App) -> Size<f32> {
        self.prompt.as_ref().map_or_else(Size::default, |prompt| {
            let (vertical, horizontal) = PROMPT_INSETS;
            prompt.preferred_size(window, cx) + size(2. * horizontal, 2. * vertical)
        })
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
        let browser = browser_panel(ActionToolbar::new("select-files-toolbar"), &self.tree, Some(TOOLBAR), window, cx);
        let (vertical, horizontal) = PROMPT_INSETS;
        let north = self.prompt.clone().map(|prompt| div().flex_none().px(px(horizontal)).py(px(vertical)).child(prompt));
        div().size_full().flex().flex_col().children(north).child(div().flex_1().min_h_0().child(browser))
    }
}
