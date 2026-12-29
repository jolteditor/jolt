// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/util/EditSourceOnEnterKeyHandler.java
// - platform/lang-impl/src/com/intellij/platform/ide/navigation/impl/IdeNavigationService.kt

//! What Enter does in a tree whose rows lead to places in files: it goes to those of all selected rows.

use gpui::{App, Context, Entity};
use jolt_ui::advanced_settings::ENTER_FOCUSES_EDITOR;
use jolt_ui::tree::{Tree, TreeEvent, TreeId};

/// `ide.source.file.navigation.limit`.
const MOST_SOURCES: usize = 100;

/// The selected rows that lead to a source, in the order they were selected, a hundred at most (`limitRequestsToNavigate`).
pub(crate) fn selected_sources<T: TreeId>(tree: &Tree<T>, has_source: impl Fn(&T) -> bool) -> Vec<T> {
    tree.selection_order().into_iter().filter(|id| has_source(id)).take(MOST_SOURCES).collect()
}

/// `EditSourceOnEnterKeyHandler.install`: `open` goes to the source of a row that `has_source`, with the focus or without. Without
/// such a row Enter expands or collapses the last selected one, as in any tree.
pub(crate) fn on_enter<V: 'static, T: TreeId>(
    tree: &Entity<Tree<T>>,
    has_source: impl Fn(&V, &T, &App) -> bool + 'static,
    open: impl Fn(&mut V, &T, bool, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) {
    tree.update(cx, |tree, _| tree.set_enter_rows(|_| true));
    cx.subscribe(tree, move |this, tree, event: &TreeEvent<T>, cx| {
        let TreeEvent::Entered(_) = event else { return };
        let sources = selected_sources(tree.read(cx), |id| has_source(this, id, cx));
        if sources.is_empty() {
            tree.update(cx, |tree, cx| tree.toggle_selected(cx));
        }
        for id in &sources {
            open(this, id, ENTER_FOCUSES_EDITOR.is_on(), cx);
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext as _, Focusable as _, IntoElement, Render, TestAppContext, Window};
    use jolt_ui::advanced_settings;
    use jolt_ui::tree::{TreeLayout, TreeNode};

    struct View {
        tree: Entity<Tree<usize>>,
        opened: Vec<(usize, bool)>,
    }

    impl Render for View {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.tree.clone()
        }
    }

    /// A folder, 0, of the files 1 and 2, and the file 3 below it.
    fn view(cx: &mut Context<View>) -> View {
        let tree = cx.new(|cx| {
            let mut tree = Tree::new(TreeLayout::from_theme(cx), |_, _, _, _| jolt_ui::tree::paint_nothing(), cx);
            tree.set_multiple_selection(true);
            let node = |id, children: Vec<_>| TreeNode { id, leaf: children.is_empty(), children };
            tree.set_roots(vec![node(0, vec![node(1, Vec::new()), node(2, Vec::new())]), node(3, Vec::new())], cx);
            tree.expand_all_of([0], cx);
            tree
        });
        on_enter(&tree, |_: &View, id, _| *id != 0, |this, id, focus, _| this.opened.push((*id, focus)), cx);
        View { tree, opened: Vec::new() }
    }

    #[gpui::test]
    fn enter_opens_all_that_is_selected(cx: &mut TestAppContext) {
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            jolt_ui::tree::bind_keys(cx);
        });
        let (view, mut cx) = cx.add_window_view(|_, cx| view(cx));
        let tree = view.read_with(&cx, |view, _| view.tree.clone());
        cx.update(|window, cx| window.focus(&tree.focus_handle(cx), cx));
        for (selected, setting, opened, expanded) in [
            (&[3, 0, 1][..], "true", &[(3, true), (1, true)][..], true),
            (&[2], "false", &[(2, false)], true),
            (&[0], "true", &[], false),
            (&[0], "true", &[], true),
        ] {
            advanced_settings::load([(ENTER_FOCUSES_EDITOR.id, setting)]);
            tree.update(&mut cx, |tree, cx| tree.select_many(selected.to_vec(), cx));
            cx.simulate_keystrokes("enter");
            let opened_now = view.update(&mut cx, |view, _| std::mem::take(&mut view.opened));
            assert_eq!(opened_now, opened, "{selected:?}");
            assert_eq!(tree.read_with(&cx, |tree, _| tree.is_expanded(&0)), expanded, "{selected:?}");
        }
        advanced_settings::load([]);
    }
}
