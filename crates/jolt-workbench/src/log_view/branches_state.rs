// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from plugins/git4idea/backend/src/ui/branch/dashboard/BranchesTree.kt.

//! What is open and selected in the tree of branches, which is kept for the project (`BranchesTreeStateHolder`).

use std::collections::BTreeSet;

use gpui::Context;
use jolt_settings::ProjectProperties;
use jolt_ui::tree::Tree;
use jolt_util::machine_path::MachinePath;
use serde_json::json;

use super::GitLogView;

const KEY: &str = "Git.Branches.Tree.State";

/// `TreeState`, by the nodes' ids.
#[derive(Clone, Debug, Default, PartialEq)]
struct BranchesState {
    expanded: BTreeSet<String>,
    selected: Vec<String>,
}

impl BranchesState {
    fn of(tree: &Tree<String>) -> Self {
        Self { expanded: tree.expanded().iter().cloned().collect(), selected: tree.selection_order() }
    }

    fn kept(project_root: &MachinePath) -> Option<Self> {
        let kept = ProjectProperties::get(project_root, KEY)?;
        let texts = |name: &str| serde_json::from_value(kept[name].clone()).ok();
        Some(Self { expanded: BTreeSet::from_iter(texts("expanded")?), selected: texts("selected")? })
    }

    fn keep(&self, project_root: &MachinePath) {
        ProjectProperties::set(project_root, KEY, json!({ "expanded": self.expanded, "selected": self.selected }));
    }

    /// `TreeState.applyTo`; the selected nodes come into view.
    fn apply_to(self, tree: &mut Tree<String>, cx: &mut Context<Tree<String>>) {
        tree.set_expanded_set(self.expanded.into_iter().collect(), cx);
        tree.select_many(self.selected, cx);
        tree.reveal_selection(false);
    }
}

/// Whether a log's own tree was used yet; until then it is as the kept one (`restoreInitialTreeState`).
#[derive(Default)]
pub(super) struct BranchesLook {
    is_used: bool,
    applied: BranchesState,
}

impl GitLogView {
    /// `runPreservingTreeState`, as the tree has other nodes: the kept state, or all open without one.
    pub(super) fn restore_branches(&mut self, cx: &mut Context<Self>) {
        if self.branches_look.is_used {
            return;
        }
        let kept = BranchesState::kept(&self.project_root);
        self.branches_look.applied = self.branches_tree.update(cx, |tree, cx| {
            match kept {
                Some(state) => state.apply_to(tree, cx),
                None => tree.expand_all(cx),
            }
            BranchesState::of(tree)
        });
    }

    /// `FilteringBranchesTree.setupTreeListeners`: keeps the state of the tree used last. What a filter opens isn't kept.
    pub(super) fn branches_used(&mut self, cx: &mut Context<Self>) {
        if self.branch_matcher().is_some() {
            return;
        }
        let state = BranchesState::of(self.branches_tree.read(cx));
        if state != self.branches_look.applied {
            state.keep(&self.project_root);
            self.branches_look = BranchesLook { is_used: true, applied: state };
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, TestAppContext};

    use super::*;

    #[gpui::test]
    fn another_log_has_the_branches_as_they_were_left(cx: &mut TestAppContext) {
        crate::test_support::connect(cx);
        let (_folder, repository) = crate::test_support::repository(&[("a.txt", "a\n")]);
        let root = repository.root().to_owned();
        ProjectProperties::keep_in_memory(MachinePath::new(&root));
        for name in ["fix/one", "topic/two"] {
            crate::test_support::git(MachinePath::new(&root), &["branch", name]);
        }
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            crate::test_support::load_texts(cx);
        });
        let open = |cx: &mut TestAppContext| {
            let view = cx.new(|cx| GitLogView::new(root.clone().into(), cx));
            view.update(cx, |view, cx| view.refresh(cx));
            cx.run_until_parked();
            view
        };
        let state = |view: &gpui::Entity<GitLogView>, cx: &TestAppContext| {
            view.read_with(cx, |view, cx| {
                let state = BranchesState::of(view.branches_tree.read(cx));
                (Vec::from_iter(state.expanded).join(" "), state.selected.join(" "))
            })
        };
        let view = open(cx);
        assert_eq!(state(&view, cx), ("Local Local/fix Local/topic".to_owned(), String::new()));
        assert!(BranchesState::kept(MachinePath::new(&root)).is_none());

        let tree = view.read_with(cx, |view, _| view.branches_tree.clone());
        tree.update(cx, |tree, cx| tree.set_expanded("Local/fix".into(), false, cx));
        tree.update(cx, |tree, cx| tree.select(Some("Local/main".into()), cx));
        cx.run_until_parked();
        let left = ("Local Local/topic".to_owned(), "Local/main".to_owned());
        assert_eq!(state(&open(cx), cx), left);

        // The filter opens everything, which isn't kept.
        view.update(cx, |view, cx| view.filter_branches("one".into(), cx));
        cx.run_until_parked();
        assert_eq!(state(&open(cx), cx), left);
    }
}
