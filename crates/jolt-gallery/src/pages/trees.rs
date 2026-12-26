//! Trees.

use gpui::{App, AppContext as _, Context, Entity, ParentElement as _, SharedString, Styled as _, Window, div, px};
use jolt_ui::checkbox_tree::{CheckPolicy, CheckboxTree};
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::tree::{self, CellState, Tree, TreeLayout, TreeNode, TreeRow};
use jolt_ui::{ActiveTheme as _, current_theme, speed_search};

use crate::gallery::Content;
use crate::specimen::{focusable, section};

type Path = &'static str;

fn files() -> Vec<TreeNode<Path>> {
    let (leaf, branch) = (TreeNode::leaf, TreeNode::branch);
    let source = branch("jolt/src", vec![leaf("jolt/src/main.rs"), leaf("jolt/src/a_module_with_a_name_too_long_for_the_tree.rs")]);
    vec![branch("jolt", vec![source, branch("jolt/target", Vec::new()), leaf("jolt/Cargo.toml"), leaf("jolt/README.md")])]
}

fn name(path: Path) -> &'static str {
    path.rsplit('/').next().unwrap_or(path)
}

fn icon(row: &TreeRow<Path>) -> &'static str {
    match name(row.id).rsplit_once('.') {
        None => "expui/nodes/folder.svg",
        Some((_, "toml")) => "expui/fileTypes/toml.svg",
        Some((_, "md")) => "expui/fileTypes/markdown.svg",
        Some(_) => "expui/fileTypes/text.svg",
    }
}

fn cell(row: &TreeRow<Path>, state: &CellState, cx: &App) -> ColoredCell {
    let theme = cx.theme();
    let selected = state.selected.then(|| current_theme::tree::forced_selection_foreground(theme)).flatten();
    let color = selected.unwrap_or_else(|| current_theme::tree::foreground(theme));
    let gray = current_theme::window::info_foreground(theme);
    let cell = ColoredCell::new(state.row_height).icon(icon(row)).append(Fragment::new(name(row.id), color));
    let cell = if row.id == "jolt" { cell.append(Fragment::new("  ~/Projects/jolt", gray)) } else { cell };
    speed_search::highlight(cell, 1, state.speed_search.as_deref())
}

fn file_tree(change: impl FnOnce(&mut Tree<Path>, &mut Context<Tree<Path>>), cx: &mut App) -> Entity<Tree<Path>> {
    cx.new(|cx| {
        let layout = TreeLayout::from_theme(cx);
        let mut tree = Tree::new(layout, |row, state, _, cx| tree::paint_element(cell(row, &state, cx)), cx);
        tree.set_cell_width(move |row, window, cx| {
            cell(row, &CellState::measuring(row, layout.row_height), cx).preferred_width(window, cx)
        });
        tree.set_search_text(|path: &Path| name(path).to_owned());
        tree.set_multiple_selection(true);
        tree.set_roots(files(), cx);
        tree.set_expanded("jolt", true, cx);
        tree.set_expanded("jolt/src", true, cx);
        tree.select(Some("jolt/src/main.rs"), cx);
        change(&mut tree, cx);
        tree
    })
}

pub fn tree(_: &mut Window, cx: &mut App) -> Content {
    let regular = file_tree(|_, _| {}, cx);
    let several = file_tree(|tree, cx| tree.select_many(vec!["jolt/src", "jolt/Cargo.toml", "jolt/README.md"], cx), cx);
    let disabled = file_tree(|tree, cx| tree.set_enabled(false, cx), cx);
    let empty = file_tree(
        |tree, cx| {
            tree.set_roots(Vec::new(), cx);
            tree.set_empty_text(Some("No files".into()), cx);
        },
        cx,
    );
    Content::new(move |_, _| {
        let sized = |tree: &Entity<Tree<Path>>| div().w(px(260.)).h(px(190.)).child(tree.clone());
        vec![
            section(
                "Trees",
                vec![
                    focusable("One selected", sized(&regular)),
                    focusable("Several selected", sized(&several)),
                    focusable("Disabled", sized(&disabled)),
                    focusable("Empty", sized(&empty)),
                ],
            )
            .note("Type to search. A row cut off at the edge shows whole while the mouse is over it."),
        ]
    })
}

pub fn checkbox_tree(_: &mut Window, cx: &mut App) -> Content {
    fn roots() -> Vec<TreeNode<SharedString>> {
        let leaf = |name: &'static str| TreeNode::leaf(SharedString::from(name));
        let branch = |name: &'static str, children| TreeNode::branch(SharedString::from(name), children);
        vec![
            branch("Inlay hints", vec![branch("Types", vec![leaf("Variables"), leaf("Closures")]), leaf("Parameter names")]),
            leaf("Code vision"),
        ]
    }
    let mut new = |enabled: bool| {
        cx.new(|cx| {
            let mut tree = CheckboxTree::new(roots(), CheckPolicy::DEFAULT, |name: &SharedString| name.clone(), cx);
            tree.tree().update(cx, |tree, cx| tree.expand_all(cx));
            tree.set_checked("Variables".into(), false, cx);
            tree.set_enabled(enabled, cx);
            tree
        })
    };
    let (regular, disabled) = (new(true), new(false));
    Content::new(move |_, _| {
        let sized = |tree: &Entity<CheckboxTree<SharedString>>| div().w(px(240.)).h(px(180.)).child(tree.clone());
        vec![section("Trees of check boxes", vec![focusable("Regular", sized(&regular)), focusable("Disabled", sized(&disabled))])]
    })
}
