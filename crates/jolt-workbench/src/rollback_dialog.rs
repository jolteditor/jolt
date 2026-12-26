// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/RollbackChangesDialog.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/LocalChangesBrowser.java
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesBrowserBase.java

//! The Rollback Changes dialog (`RollbackChangesDialog`): the local changes in a changes browser
//! with check boxes (`LocalChangesBrowser.AllChanges`), the legend of what the rollback takes, and
//! "Delete local copies of added files".

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, FontWeight, IntoElement, ParentElement, Render, Size, Styled, Window,
    div, px, size,
};
use jolt_git::{Change, FileStatus, Repository};
use jolt_settings::AppProperties;
use jolt_ui::action_toolbar::{self, ActionToolbar};
use jolt_ui::checkbox::{self, CheckBox};
use jolt_ui::colored_text::{IPAD_LEFT, TEXT_BORDER, fragments};
use jolt_ui::icons::general;
use jolt_ui::popup_menu::ContextMenu;
use jolt_ui::{ActionButton, ActiveTheme, FontMetrics};

use crate::change_diff::ChangeRequest;
use crate::changes_tree::{ChangesTree, ChangesTreeEvent, ChangesTreeOptions, Inclusion, show_browser_menu};
use crate::changes_ui::{LegendCounts, legend_fragments};
use crate::project_view::file_icon_for;
use crate::stage_tree::{self, Grouping};

/// The DSL panel's layout (`createCenterPanel`): the browser 4 pixels in (its visual padding), the legend, whose
/// `SimpleColoredComponent` is 21 tall, and the check box, each with its own gap above and below (`verticalComponentGap`, less the
/// check box's insets).
const BROWSER_X: f32 = 4.;
const LEGEND_GAP: f32 = 6.;
const LEGEND_HEIGHT: f32 = 21.;
const CHECKBOX_GAP: f32 = 2.;
/// The browser's scroll pane: its border, and the tree's least viewport
/// (`AsyncChangesTree.getPreferredScrollableViewportSize`).
const SCROLL_BORDER: f32 = 1.;
const VIEWPORT: (f32, f32) = (350., 400.);
/// The browser's `minimumSize`, both ways.
const BROWSER_MINIMUM: f32 = 100.;
const DELETE_ADDED: &str = "Delete local copies of added files";
const DELETE_ADDED_KEY: &str = "delete.locally.added.files";

pub(crate) struct RollbackDialog {
    repository: Repository,
    project_root: PathBuf,
    changes: Vec<Change>,
    /// The changes the rollback takes, by path from the repository root.
    included: Inclusion,
    tree: Entity<ChangesTree>,
    menu: ContextMenu,
    delete_added: bool,
}

impl RollbackDialog {
    /// `ShowDiffAction` in the dialog's changes (`ChangesBrowserBase.showDiff`): the selected changes, or all of them from the
    /// selected one on, against `HEAD` in a diff window.
    fn show_diff(&mut self, cx: &mut Context<Self>) {
        let (chain, index) = {
            let (files, index) = self.tree.read(cx).selection_or_all(cx);
            let head = self.repository.head();
            let changes: HashMap<&Path, &Change> = self.changes.iter().map(|change| (change.path.as_path(), change)).collect();
            let changes = files.into_iter().filter_map(|file| changes.get(file.path.as_path()));
            let request = |change: &&Change| ChangeRequest::local(self.repository.root(), change, head.as_deref());
            (changes.map(request).collect::<Vec<_>>(), index)
        };
        if !chain.is_empty() {
            crate::diff_window::open(chain, index, &self.project_root, cx.entity_id(), cx);
        }
    }

    /// The dialog over the repository's changes, `include` checked (`setIncludedChangesBy`).
    pub fn new(repository: Repository, project_root: &Path, include: &[PathBuf], cx: &mut Context<Self>) -> Self {
        let changes = repository.status().map(|status| status.changes).unwrap_or_default();
        let module = project_root.strip_prefix(repository.root()).map(Path::to_path_buf).unwrap_or_default();
        let name = project_root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let nodes = stage_tree::local_changes(&changes, &module, &name, Grouping::default());
        let included: Inclusion = Default::default();
        included.borrow_mut().extend(changes.iter().filter(|change| include.contains(&change.path)).map(|change| change.path.clone()));
        let options = ChangesTreeOptions {
            icon: file_icon_for,
            inclusion: Some(included.clone()),
            folds: false,
            hover_operations: false,
            // `ChangesBrowserBase` registers Show Diff's shortcut on itself.
            actions: &["Diff.ShowDiff", "Diff.ShowStandaloneDiff"],
        };
        let tree = cx.new(|cx| ChangesTree::new(options, |tree| tree, cx));
        cx.subscribe(&tree, |this, _, event: &ChangesTreeEvent, cx| match event {
            ChangesTreeEvent::Open | ChangesTreeEvent::Perform(_) => this.show_diff(cx),
            ChangesTreeEvent::InclusionChanged => cx.notify(),
            ChangesTreeEvent::ContextMenu(position) => {
                show_browser_menu(|this| &mut this.menu, *position, !this.changes.is_empty(), Self::show_diff, cx)
            }
            ChangesTreeEvent::SelectionChanged | ChangesTreeEvent::Operation(..) => {}
        })
        .detach();
        tree.update(cx, |tree, cx| {
            tree.set_nodes(nodes, repository.root(), &module, cx);
            tree.reset_state(cx);
        });
        let delete_added = AppProperties::get(DELETE_ADDED_KEY).and_then(|value| value.as_bool()).unwrap_or(false);
        Self { repository, project_root: project_root.to_owned(), changes, included, tree, menu: ContextMenu::default(), delete_added }
    }

    pub fn tree_focus(&self, cx: &App) -> FocusHandle {
        self.tree.focus_handle(cx)
    }

    /// The center panel's preferred size, as the dialog packs it: before the tree has its changes, without which the legend is
    /// hidden (`CommitLegendPanel.update`).
    pub fn preferred_size(cx: &App) -> Size<f32> {
        let browser = action_toolbar::height(cx.theme()) + VIEWPORT.1 + 2. * SCROLL_BORDER;
        size(BROWSER_X + VIEWPORT.0 + 2. * SCROLL_BORDER, browser + checkbox::HEIGHT + 2. * CHECKBOX_GAP)
    }

    /// The center panel's least size, with its legend shown.
    pub fn minimum_size(window: &Window, cx: &App) -> Size<f32> {
        let rest = LEGEND_HEIGHT + 2. * LEGEND_GAP + checkbox::HEIGHT + 2. * CHECKBOX_GAP;
        size((BROWSER_X + BROWSER_MINIMUM).max(CheckBox::width(DELETE_ADDED, window, cx)), BROWSER_MINIMUM + rest)
    }

    pub fn has_included(&self) -> bool {
        !self.included.borrow().is_empty()
    }

    /// What the dialog's Rollback takes: the repository, the included changes, and whether to delete the added files.
    pub fn chosen(&self) -> (Repository, Vec<Change>, bool) {
        AppProperties::set(DELETE_ADDED_KEY, self.delete_added.into());
        (self.repository.clone(), self.included_changes(), self.delete_added)
    }

    fn included_changes(&self) -> Vec<Change> {
        let included = self.included.borrow();
        self.changes.iter().filter(|change| included.contains(&change.path)).cloned().collect()
    }
}

impl Render for RollbackDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let border = theme.color_or("Borders.color", 0x26282C);
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let mut counts = LegendCounts::default();
        let included = self.included_changes();
        for change in &included {
            match change.status {
                FileStatus::Added => counts.added += 1,
                FileStatus::Deleted => counts.deleted += 1,
                FileStatus::Modified | FileStatus::Conflict => counts.modified += 1,
            }
        }
        let legend = legend_fragments(counts, None, window, cx);
        // "Delete local copies" is for added files the rollback takes.
        let has_added = included.iter().any(|change| change.status == FileStatus::Added);
        let has_rows = self.tree.read(cx).has_rows(cx);
        let expand = self.tree.downgrade();
        let collapse = self.tree.downgrade();
        let toolbar = ActionToolbar::new("rollback-toolbar")
            .button(
                ActionButton::new("rollback-diff", "expui/vcs/diff.svg")
                    .action("Diff.ShowDiff", None)
                    .disabled(self.changes.is_empty())
                    .on_click(cx.listener(|this, _, _, cx| this.show_diff(cx))),
            )
            .separator()
            .button(
                ActionButton::new("rollback-view-options", "expui/general/show.svg")
                    .action("ChangesView.GroupBy", None)
                    .dropdown(true)
                    .unported(),
            )
            .spacer()
            .button(ActionButton::new("rollback-expand", general::EXPAND_ALL).action("ExpandAll", None).disabled(!has_rows).on_click(
                move |_, _, cx| {
                    expand.update(cx, |tree, cx| tree.expand_all(cx)).ok();
                },
            ))
            .button(
                ActionButton::new("rollback-collapse", general::COLLAPSE_ALL).action("CollapseAll", None).disabled(!has_rows).on_click(
                    move |_, _, cx| {
                        collapse.update(cx, |tree, cx| tree.collapse_all(cx)).ok();
                    },
                ),
            );
        let this = cx.weak_entity();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                // `LocalChangesBrowser`: its toolbar over the tree's scroll pane.
                div()
                    .flex_1()
                    .min_h_0()
                    .ml(px(BROWSER_X))
                    .flex()
                    .flex_col()
                    .child(toolbar)
                    .child(div().flex_1().min_h_0().border_1().border_color(border).child(self.tree.clone())),
            )
            // `CommitLegendPanel`'s `SimpleColoredComponent`, which only shows with something to tell (`update`).
            .children((!legend.is_empty()).then(|| {
                div().flex_none().my(px(LEGEND_GAP)).ml(px(BROWSER_X)).h(px(LEGEND_HEIGHT)).relative().child(
                    fragments(legend, window, cx)
                        .absolute()
                        .left(px(IPAD_LEFT + TEXT_BORDER))
                        .top(metrics.top_for_baseline(metrics.colored_component_baseline(LEGEND_HEIGHT as i32)))
                        .line_height(metrics.line_height()),
                )
            }))
            .child(div().flex_none().my(px(CHECKBOX_GAP)).child(
                CheckBox::new("delete-added", DELETE_ADDED, self.delete_added).enabled(has_added).on_toggle(move |checked, _, cx| {
                    this.update(cx, |this, cx| {
                        this.delete_added = checked;
                        cx.notify();
                    })
                    .ok();
                }),
            ))
            .children(self.menu.render(window))
    }
}
