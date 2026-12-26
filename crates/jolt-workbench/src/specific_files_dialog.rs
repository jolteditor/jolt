// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/SpecificFilesViewDialog.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/UnversionedViewDialog.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/IgnoredViewDialog.java

//! The dialog with all the unversioned or ignored files, which the Commit tool window's trees link to when they are too many to
//! list there (`SpecificFilesViewDialog`).

use std::path::PathBuf;

use gpui::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, ParentElement as _, Render, SharedString,
    Size, Styled as _, Window, div, size,
};
use jolt_ui::action_toolbar::{self, ActionToolbar};
use jolt_ui::icons::general;
use jolt_ui::popup_menu::{ActionGroups, ContextMenu, MenuEntry, present};
use jolt_ui::{ActionButton, ActiveTheme as _};

use crate::changes_tree::{ChangesTree, ChangesTreeEvent, ChangesTreeOptions, TreeKind, show_dialog_menu, with_view_options};
use crate::context_menus::{is_ignore_action, present_ignore_group};
use crate::project_view::file_icon_for;
use crate::stage_tree::{self, Kind, NodeId, Place};

/// `createActionToolbar`'s place.
const TOOLBAR: Option<&str> = Some("SPECIFIC_FILES_DIALOG");
const ADD: &str = "ChangesView.AddUnversioned";
const DELETE: &str = "$Delete";
/// `AsyncChangesTree.getPreferredScrollableViewportSize`, in the scroll pane's border.
const VIEWPORT: (f32, f32) = (350., 400.);
const SCROLL_BORDER: f32 = 1.;

pub(crate) struct SpecificFilesDialog {
    kind: Kind,
    /// The repository's folder.
    root: PathBuf,
    project: PathBuf,
    tree: Entity<ChangesTree>,
    menu: ContextMenu,
}

/// What the dialog has its owner do to the selected files.
pub(crate) enum SpecificFilesEvent {
    /// Opens them, which closes the dialog.
    Open(Vec<PathBuf>),
    Add(Vec<PathBuf>),
    Delete(Vec<PathBuf>),
    /// Runs one of the ignore group's actions on them.
    Ignore(SharedString, Vec<PathBuf>),
}

impl EventEmitter<SpecificFilesEvent> for SpecificFilesDialog {}

impl SpecificFilesDialog {
    /// Over the files of a kind that isn't under version control, by path from the repository's folder `root`.
    pub fn new(kind: Kind, root: PathBuf, project: PathBuf, files: Vec<PathBuf>, cx: &mut Context<Self>) -> Self {
        let options = ChangesTreeOptions {
            kind: TreeKind::Files,
            project: project.clone(),
            icon: file_icon_for,
            inclusion: None,
            actions: if kind.is_ignored() { &[DELETE] } else { &[ADD, DELETE] },
        };
        let tree = cx.new(|cx| ChangesTree::new(options, cx));
        cx.subscribe(&tree, |this, _, event: &ChangesTreeEvent, cx| match event {
            ChangesTreeEvent::Open => {
                let files: Vec<PathBuf> = this.selected(cx).into_iter().filter(|file| file.is_file()).collect();
                if !files.is_empty() {
                    cx.emit(SpecificFilesEvent::Open(files));
                }
            }
            ChangesTreeEvent::Perform(id) => this.perform(id, cx),
            ChangesTreeEvent::ContextMenu(position) => {
                show_dialog_menu(|this| &mut this.menu, *position, Self::menu_entries, |this, id, cx| this.perform(id, cx), cx)
            }
            // The toolbar follows the selection.
            ChangesTreeEvent::SelectionChanged { .. } => cx.notify(),
            _ => {}
        })
        .detach();
        let mut dialog = Self { kind, root, project, tree, menu: ContextMenu::default() };
        dialog.set_files(files, cx);
        dialog
    }

    /// VcsBundle `dialog.title.ignored.files`, `dialog.title.unversioned.files`.
    pub fn title(&self) -> &'static str {
        if self.kind.is_ignored() { "Ignored Files" } else { "Unversioned Files" }
    }

    /// Shows the files there are now (`changeListUpdateDone`).
    pub fn set_files(&mut self, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        let build = move |place: &Place, grouping| stage_tree::file_paths(&files, place, grouping);
        self.tree.update(cx, |tree, cx| tree.set_nodes(Place::new(&self.root, &self.project), build, cx));
        cx.notify();
    }

    pub fn tree_focus(&self, cx: &App) -> FocusHandle {
        self.tree.focus_handle(cx)
    }

    /// The panel's preferred size, as the dialog packs it before the tree has its files.
    pub fn preferred_size(cx: &App) -> Size<f32> {
        size(VIEWPORT.0 + 2. * SCROLL_BORDER, action_toolbar::height(cx.theme()) + VIEWPORT.1 + 2. * SCROLL_BORDER)
    }

    fn selected(&self, cx: &App) -> Vec<PathBuf> {
        self.tree.read(cx).selected_files(cx).into_iter().map(|file| self.root.join(&file.path)).collect()
    }

    /// What the ignore actions take (`IgnoreFileActionGroup.getSelectedFiles`): the selected files' own rows, or else every file
    /// under the selection.
    fn to_ignore(&self, cx: &App) -> Vec<PathBuf> {
        let exact = self.tree.read(cx).selected_nodes(cx).into_iter().filter_map(|node| match &node.id {
            NodeId::File(.., path) => Some(self.root.join(path)),
            _ => None,
        });
        let exact: Vec<PathBuf> = exact.collect();
        if exact.is_empty() { self.selected(cx) } else { exact }
    }

    fn perform(&mut self, id: &str, cx: &mut Context<Self>) {
        let files = self.selected(cx);
        match id {
            _ if files.is_empty() => {}
            ADD => cx.emit(SpecificFilesEvent::Add(files)),
            DELETE => cx.emit(SpecificFilesEvent::Delete(files)),
            id if is_ignore_action(id) => cx.emit(SpecificFilesEvent::Ignore(id.to_owned().into(), self.to_ignore(cx))),
            _ => {}
        }
    }

    /// `Unversioned.Files.Dialog.Popup`, or Delete alone for ignored files.
    fn menu_entries(&self, cx: &App) -> Vec<MenuEntry> {
        let (has_files, is_ignored, to_ignore) = (!self.selected(cx).is_empty(), self.kind.is_ignored(), self.to_ignore(cx));
        present(ActionGroups::entries_at("Unversioned.Files.Dialog.Popup", "ChangesViewPopup", cx), &move |item| {
            item.set_enabled(true);
            match item.id.as_ref() {
                DELETE => {
                    item.text = "Delete\u{2026}".into();
                    has_files
                }
                ADD => has_files && !is_ignored,
                "Git.Ignore.File" => has_files && !is_ignored && present_ignore_group(item, &to_ignore, &self.root),
                id if is_ignore_action(id) => true,
                // There are no changelists to move files to.
                _ => false,
            }
        })
    }
}

impl Render for SpecificFilesDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().color_or("Borders.color", 0x26282C);
        let has_selected = !self.tree.read(cx).selected_files(cx).is_empty();
        let (expand, collapse) = (self.tree.downgrade(), self.tree.downgrade());
        let mut toolbar = ActionToolbar::new("specific-files-toolbar");
        if !self.kind.is_ignored() {
            toolbar = toolbar.button(
                ActionButton::new("specific-files-add", general::ADD)
                    .action(ADD, TOOLBAR)
                    .disabled(!has_selected)
                    .on_click(cx.listener(|this, _, _, cx| this.perform(ADD, cx))),
            );
        }
        let toolbar = toolbar
            .button(
                ActionButton::new("specific-files-delete", "expui/general/remove.svg")
                    .action(DELETE, TOOLBAR)
                    .disabled(!has_selected)
                    .on_click(cx.listener(|this, _, _, cx| this.perform(DELETE, cx))),
            )
            .separator()
            .button(with_view_options(
                ActionButton::new("specific-files-group-by", "expui/general/show.svg").action("ChangesView.GroupBy", TOOLBAR),
                &self.tree,
            ))
            .spacer()
            .button(ActionButton::new("specific-files-expand", general::EXPAND_ALL).action("ExpandAll", TOOLBAR).on_click(
                move |_, _, cx| {
                    expand.update(cx, |tree, cx| tree.expand_all(cx)).ok();
                },
            ))
            .button(ActionButton::new("specific-files-collapse", general::COLLAPSE_ALL).action("CollapseAll", TOOLBAR).on_click(
                move |_, _, cx| {
                    collapse.update(cx, |tree, cx| tree.collapse_all(cx)).ok();
                },
            ));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(div().flex_1().min_h_0().border_1().border_color(border).child(self.tree.clone()))
            .children(self.menu.render(window))
    }
}
