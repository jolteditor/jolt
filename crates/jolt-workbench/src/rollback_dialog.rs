// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/RollbackChangesDialog.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ui/LocalChangesBrowser.java
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesTree.java (inclusion)

//! The Rollback Changes dialog (`RollbackChangesDialog`): the local changes in a changes browser
//! with check boxes (`LocalChangesBrowser.AllChanges`), the legend of what the rollback takes, and
//! "Delete local copies of added files".

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, FontWeight, IntoElement, ParentElement, Render, Size, Styled, Window,
    div, px, size,
};
use jolt_git::{Change, FileStatus, Repository};
use jolt_ui::action_toolbar::{self, ActionToolbar};
use jolt_ui::checkbox::{self, CheckBox};
use jolt_ui::colored_text::{IPAD_LEFT, TEXT_BORDER, fragments};
use jolt_ui::icons::general;
use jolt_ui::tree::{CellState, Tree, TreeLayout, TreeRow};
use jolt_ui::{ActionButton, ActiveTheme, FontMetrics};

use crate::changes_ui::{LegendCounts, inclusion_cell, legend_fragments};
use crate::stage_tree::{self, NodeId};

/// The DSL panel's layout (`createCenterPanel`): the browser 4 pixels in (its visual padding),
/// 6 above the legend row, whose `SimpleColoredComponent` is 21 tall, 8 above the check box's
/// row, and 2 under it.
const BROWSER_X: f32 = 4.;
const LEGEND_GAP: f32 = 6.;
const LEGEND_HEIGHT: f32 = 21.;
const CHECKBOX_GAP: f32 = 8.;
const BOTTOM_GAP: f32 = 2.;
/// The browser's scroll pane: its border, and the tree's least viewport
/// (`AsyncChangesTree.getPreferredScrollableViewportSize`).
const SCROLL_BORDER: f32 = 1.;
const VIEWPORT: (f32, f32) = (350., 400.);
/// The browser's `minimumSize`, both ways.
const BROWSER_MINIMUM: f32 = 100.;
const DELETE_ADDED: &str = "Delete local copies of added files";

pub(crate) struct RollbackDialog {
    repository: Repository,
    changes: Vec<Change>,
    nodes: Vec<stage_tree::Node>,
    /// The changes the rollback takes, by path from the repository root.
    included: HashSet<PathBuf>,
    tree: Entity<Tree<NodeId>>,
    delete_added: bool,
}

impl RollbackDialog {
    /// `ShowDiffAction` in the dialog's changes: every change against `HEAD` in a diff window,
    /// from the selected file.
    fn show_diff(&mut self, cx: &mut Context<Self>) {
        let selected = match self.tree.read(cx).selected() {
            Some(NodeId::File(_, _, path)) => Some(path.clone()),
            _ => None,
        };
        let index = selected.and_then(|path| self.changes.iter().position(|change| change.path == path)).unwrap_or(0);
        let head = self.repository.head();
        let root = self.repository.root().to_path_buf();
        let chain = self.changes.iter().map(|change| crate::change_diff::ChangeRequest::local(&root, change, head.as_deref())).collect();
        crate::diff_window::open(chain, index, cx);
    }

    /// The dialog over the repository's changes, `include` checked (`setIncludedChangesBy`), the
    /// tree open down to them and the first selected (`resetTreeState`).
    pub fn new(repository: Repository, project_root: &Path, include: &[PathBuf], cx: &mut Context<Self>) -> Self {
        let changes = repository.status().map(|status| status.changes).unwrap_or_default();
        let module = project_root.strip_prefix(repository.root()).map(Path::to_path_buf).unwrap_or_default();
        let name = project_root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let nodes = stage_tree::local_changes(&changes, &module, &name);
        let included: HashSet<PathBuf> =
            changes.iter().filter(|change| include.contains(&change.path)).map(|change| change.path.clone()).collect();
        let view = cx.weak_entity();
        // `ChangesTree`'s speed search, a change by its file name.
        let search_texts = stage_tree::SearchTexts::default();
        stage_tree::fill_search_texts(&search_texts, &nodes, repository.root(), &module, true);
        let tree = cx.new(|cx| {
            let renderer = move |row: &TreeRow<NodeId>, state: CellState, _: &mut Window, cx: &mut App| match view.upgrade() {
                Some(view) => view.read(cx).cell(&row.id, state, view.downgrade(), cx),
                None => jolt_ui::tree::paint_nothing(),
            };
            let mut tree = Tree::new(TreeLayout::from_theme(cx), renderer, cx).scrolls_sideways(false);
            tree.set_search_text(move |id: &NodeId| search_texts.borrow().get(id).cloned().unwrap_or_default());
            tree
        });
        let roots = stage_tree::tree_nodes(&nodes);
        // The nodes over the included files open, and the first of those files selected.
        let mut open = Vec::new();
        let mut first = None;
        fn walk(
            nodes: &[stage_tree::Node],
            included: &HashSet<PathBuf>,
            path: &mut Vec<NodeId>,
            open: &mut Vec<NodeId>,
            first: &mut Option<NodeId>,
        ) {
            for node in nodes {
                if let Some(file) = &node.file
                    && included.contains(&file.path)
                {
                    open.extend(path.iter().cloned());
                    first.get_or_insert_with(|| node.id.clone());
                }
                path.push(node.id.clone());
                walk(&node.children, included, path, open, first);
                path.pop();
            }
        }
        walk(&nodes, &included, &mut Vec::new(), &mut open, &mut first);
        open.extend(nodes.iter().map(|node| node.id.clone()));
        tree.update(cx, |tree, cx| {
            tree.set_roots(roots, cx);
            tree.expand_all_of(open, cx);
            tree.select(first, cx);
        });
        Self { repository, changes, nodes, included, tree, delete_added: false }
    }

    pub fn tree_focus(&self, cx: &App) -> FocusHandle {
        self.tree.focus_handle(cx)
    }

    /// The center panel's preferred size, as the dialog packs it: before the browser's toolbar has its actions and
    /// the tree its changes, without which the legend is hidden (`CommitLegendComponent.update`).
    pub fn preferred_size(cx: &App) -> Size<f32> {
        let browser = action_toolbar::loading_height(cx.theme()) + VIEWPORT.1 + 2. * SCROLL_BORDER;
        size(BROWSER_X + VIEWPORT.0 + 2. * SCROLL_BORDER, browser + CHECKBOX_GAP + checkbox::HEIGHT + BOTTOM_GAP)
    }

    /// The center panel's least size, with its legend shown.
    pub fn minimum_size(window: &Window, cx: &App) -> Size<f32> {
        let rest = LEGEND_GAP + LEGEND_HEIGHT + CHECKBOX_GAP + checkbox::HEIGHT + BOTTOM_GAP;
        size((BROWSER_X + BROWSER_MINIMUM).max(CheckBox::width(DELETE_ADDED, window, cx)), BROWSER_MINIMUM + rest)
    }

    pub fn has_included(&self) -> bool {
        !self.included.is_empty()
    }

    /// `RollbackWorker.doRollback` with the included changes.
    pub fn rollback(&self) -> jolt_git::Result<()> {
        let changes: Vec<Change> = self.changes.iter().filter(|change| self.included.contains(&change.path)).cloned().collect();
        self.repository.rollback(&changes, self.delete_added)
    }

    fn included_changes(&self) -> impl Iterator<Item = &Change> {
        self.changes.iter().filter(|change| self.included.contains(&change.path))
    }

    /// A node's inclusion: all its files, none, or some (`ChangesTree.getNodeStatus`).
    fn inclusion(&self, id: &NodeId) -> Option<bool> {
        let node = stage_tree::find(&self.nodes, id)?;
        let files = node.all_files();
        let count = files.iter().filter(|file| self.included.contains(&file.path)).count();
        if count == files.len() {
            Some(true)
        } else if count == 0 {
            Some(false)
        } else {
            None
        }
    }

    fn toggle(&mut self, id: &NodeId, cx: &mut Context<Self>) {
        let Some(node) = stage_tree::find(&self.nodes, id) else { return };
        let paths: Vec<PathBuf> = node.all_files().into_iter().map(|file| file.path.clone()).collect();
        if self.inclusion(id) == Some(true) {
            for path in &paths {
                self.included.remove(path);
            }
        } else {
            self.included.extend(paths);
        }
        cx.notify();
    }

    fn cell(&self, id: &NodeId, state: CellState, view: gpui::WeakEntity<Self>, cx: &App) -> jolt_ui::tree::CellPainter {
        let Some(node) = stage_tree::find(&self.nodes, id) else { return jolt_ui::tree::paint_nothing() };
        let root = self.repository.root().to_path_buf();
        let cell = stage_tree::node_cell(node, |path| crate::project_view::file_icon_for(&root.join(path)), state.row_height, cx.theme());
        // `ChangesBrowserNodeRenderer`: the speed search's matches in all the text.
        let cell = jolt_ui::speed_search::highlight(cell, usize::MAX, state.speed_search.as_deref());
        let (id, included, row_height) = (id.clone(), self.inclusion(id), state.row_height);
        std::rc::Rc::new(move |_, _| {
            let (view, id) = (view.clone(), id.clone());
            inclusion_cell(included, cell.clone(), row_height, move |cx| {
                view.update(cx, |this, cx| this.toggle(&id, cx)).ok();
            })
        })
    }
}

impl Render for RollbackDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let border = theme.color_or("Borders.color", 0x26282C);
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let mut counts = LegendCounts::default();
        for change in self.included_changes() {
            match change.status {
                FileStatus::Added => counts.added += 1,
                FileStatus::Deleted => counts.deleted += 1,
                FileStatus::Modified | FileStatus::Conflict => counts.modified += 1,
            }
        }
        let legend = legend_fragments(counts, None, window, cx);
        // "Delete local copies" is for added files the rollback takes.
        let has_added = self.included_changes().any(|change| change.status == FileStatus::Added);
        let has_rows = !self.tree.read(cx).rows().is_empty();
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
            .pb(px(BOTTOM_GAP))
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
            .child(
                // `CommitLegendComponent`'s `SimpleColoredComponent`.
                div().flex_none().mt(px(LEGEND_GAP)).ml(px(BROWSER_X)).h(px(LEGEND_HEIGHT)).relative().child(
                    fragments(legend, window, cx)
                        .absolute()
                        .left(px(IPAD_LEFT + TEXT_BORDER))
                        .top(metrics.top_for_baseline(metrics.colored_component_baseline(LEGEND_HEIGHT as i32)))
                        .line_height(metrics.line_height()),
                ),
            )
            .child(div().flex_none().mt(px(CHECKBOX_GAP)).child(
                CheckBox::new("delete-added", DELETE_ADDED, self.delete_added && has_added).enabled(has_added).on_toggle(
                    move |checked, _, cx| {
                        this.update(cx, |this, cx| {
                            this.delete_added = checked;
                            cx.notify();
                        })
                        .ok();
                    },
                ),
            ))
    }
}
