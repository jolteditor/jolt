// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/AbstractSelectFilesDialog.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/SelectFilesDialog.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/SelectFilePathsDialog.java

//! The dialog that asks which of several files to do something with: a changes tree with check boxes, all of them checked at first.
//! It can also show files only, which can be deleted there.

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, IntoElement, ParentElement as _, Render, Size, Styled as _,
    Subscription, WeakEntity, Window, div, px, size,
};
use jolt_icons::expui::general;
use jolt_ui::ActionButton;
use jolt_ui::action_toolbar::ActionToolbar;
use jolt_ui::dialog::DialogWrapper;
use jolt_ui::multi_line_label::MultiLineLabel;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::changes_tree::{ChangesTree, ChangesTreeEvent, ChangesTreeOptions, Inclusion, TreeKind, browser_panel};
use crate::file_statuses::FileStatuses;
use crate::project_view::file_icon_for;
use crate::stage_tree::{self, Kind, Place};
use crate::workbench::Workbench;

/// `createActionToolbar`'s place.
const TOOLBAR: &str = "VcsSelectFilesDialog";
/// The prompt's border (`createNorthPanel`), at its top and bottom and at its sides.
const PROMPT_INSETS: (f32, f32) = (5., 1.);

pub(crate) struct SelectFilesDialog {
    /// By path from the folder that all are in.
    files: Vec<MachinePathBuf>,
    included: Inclusion,
    tree: Entity<ChangesTree>,
    prompt: Option<MultiLineLabel>,
    deletable: Option<Deletable>,
}

/// What it takes to delete the files (`VirtualFileDeleteProvider`).
struct Deletable {
    root: MachinePathBuf,
    project: MachinePathBuf,
    workbench: WeakEntity<Workbench>,
    _changes: [Subscription; 2],
}

const DELETE: &str = "$Delete";

/// A tree of files by their path from `root` (`AsyncChangesTreeImpl`), with check boxes for what is `included`, if they are given.
pub(crate) fn files_tree(
    kind: Kind,
    files: Vec<MachinePathBuf>,
    root: &MachinePath,
    project: &MachinePath,
    included: Option<Inclusion>,
    cx: &mut App,
) -> Entity<ChangesTree> {
    let options = ChangesTreeOptions {
        kind: TreeKind::Browser,
        project: project.to_owned(),
        icon: file_icon_for,
        inclusion: included,
        actions: &[DELETE],
        opens: false,
    };
    let tree = cx.new(|cx| ChangesTree::new(options, cx));
    show_files(&tree, kind, files, root, project, cx);
    tree.update(cx, |tree, cx| {
        tree.mark_problems();
        tree.reset_state(cx);
    });
    tree
}

fn show_files(tree: &Entity<ChangesTree>, kind: Kind, files: Vec<MachinePathBuf>, root: &MachinePath, project: &MachinePath, cx: &mut App) {
    tree.update(cx, |tree, cx| {
        tree.set_nodes(Place::new(root, project), move |place, grouping| stage_tree::plain_files(kind, &files, place, grouping), cx);
    });
}

impl SelectFilesDialog {
    /// Over files by their path from `root`: the repository's folder, or one that several repositories are in. Their `kind` tells
    /// how they look.
    pub fn new(kind: Kind, files: Vec<MachinePathBuf>, root: &MachinePath, project: &MachinePath, cx: &mut Context<Self>) -> Self {
        let included = Inclusion::default();
        for file in &files {
            included.borrow_mut().set(file, true);
        }
        let tree = files_tree(kind, files.clone(), root, project, Some(included.clone()), cx);
        Self { files, included, tree, prompt: None, deletable: None }
    }

    /// Untracked files that can't be chosen but deleted (`selectableFiles` false, `deletableFiles` true).
    pub fn to_look_at(
        files: Vec<MachinePathBuf>,
        root: &MachinePath,
        project: &MachinePath,
        workbench: WeakEntity<Workbench>,
        cx: &mut Context<Self>,
    ) -> Self {
        let tree = files_tree(Kind::Unversioned, files.clone(), root, project, None, cx);
        let deletes = cx.subscribe(&tree, |this, _, event: &ChangesTreeEvent, cx| match event {
            ChangesTreeEvent::Perform(id) if id == DELETE => this.delete(cx),
            ChangesTreeEvent::SelectionChanged { .. } => cx.notify(),
            _ => {}
        });
        let changes = cx.observe_global::<FileStatuses>(Self::leave_out_deleted);
        let deletable = Deletable { root: root.to_owned(), project: project.to_owned(), workbench, _changes: [deletes, changes] };
        Self { files, included: Inclusion::default(), tree, prompt: None, deletable: Some(deletable) }
    }

    /// Asks as deleting files elsewhere does.
    fn delete(&mut self, cx: &mut Context<Self>) {
        let Some(deletable) = &self.deletable else { return };
        let files: Vec<MachinePathBuf> =
            self.tree.read(cx).selected_files(cx).into_iter().map(|file| deletable.root.join(&file.path)).collect();
        let (view, workbench) = (cx.entity_id(), deletable.workbench.clone());
        // The dialog's window is being updated.
        cx.defer(move |cx| {
            let Some(window) = DialogWrapper::window_of(view, cx) else { return };
            let deleted = window.update(cx, |_, window, cx| workbench.update(cx, |this, cx| this.delete_to_trash(files, window, cx)));
            if let Err(error) = deleted.and_then(|deleted| deleted) {
                log::error!("cannot delete the files: {error}");
            }
        });
    }

    /// `VirtualFileList.buildTreeModel`: files that are gone don't show.
    fn leave_out_deleted(&mut self, cx: &mut Context<Self>) {
        let Some(deletable) = &self.deletable else { return };
        let left: Vec<MachinePathBuf> =
            self.files.iter().filter(|file| crate::files::exists(&deletable.root.join(file), cx)).cloned().collect();
        if left.len() < self.files.len() {
            show_files(&self.tree, Kind::Unversioned, left.clone(), &deletable.root, &deletable.project, cx);
            self.files = left;
            cx.notify();
        }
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
    pub fn chosen(&self) -> Vec<MachinePathBuf> {
        let included = self.included.borrow();
        self.files.iter().filter(|file| included.contains(file)).cloned().collect()
    }
}

impl Render for SelectFilesDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut toolbar = ActionToolbar::new("select-files-toolbar");
        if self.deletable.is_some() {
            toolbar = toolbar
                .button(
                    ActionButton::new("select-files-delete", general::REMOVE)
                        .action(DELETE, Some(TOOLBAR))
                        .disabled(self.tree.read(cx).selected_files(cx).is_empty())
                        .on_click(cx.listener(|this, _, _, cx| this.delete(cx))),
                )
                .separator();
        }
        let browser = browser_panel(toolbar, &self.tree, Some(TOOLBAR), window, cx);
        let (vertical, horizontal) = PROMPT_INSETS;
        let north = self.prompt.clone().map(|prompt| div().flex_none().px(px(horizontal)).py(px(vertical)).child(prompt));
        div().size_full().flex().flex_col().children(north).child(div().flex_1().min_h_0().child(browser))
    }
}
