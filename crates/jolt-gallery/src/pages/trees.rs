//! Trees.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, Focusable as _, IntoElement as _, ParentElement as _, SharedString, Styled as _, Window, div, px,
};
use jolt_theme::Color;
use jolt_ui::checkbox_tree::{CheckPolicy, CheckboxTree};
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::combo_box::{self, ComboBox};
use jolt_ui::error_stripe::ErrorStripe;
use jolt_ui::multiline_cell::{self, MultilineCell};
use jolt_ui::scrollbar::pane_border;
use jolt_ui::table::TableColumn;
use jolt_ui::tree::{self, CellState, Dragging, NodeEditor, Tree, TreeDrop, TreeEvent, TreeLayout, TreeNode, TreeRow};
use jolt_ui::tree_table::TreeTable;
use jolt_ui::{ActiveTheme as _, DropPlace, RowDrops, current_theme, speed_search};

use crate::gallery::Content;
use crate::specimen::{draggable, focusable, section};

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

/// The nodes of the tree table, and of the trees with rows to drag.
fn modules() -> Vec<TreeNode<Path>> {
    let (leaf, branch) = (TreeNode::leaf, TreeNode::branch);
    let source = branch("src", vec![branch("editor", vec![leaf("caret.rs"), leaf("folding.rs")]), leaf("main.rs")]);
    vec![source, branch("docs", vec![leaf("features.md")]), leaf("Cargo.toml")]
}

/// The nodes beside one, and its place among them.
fn siblings<'a>(nodes: &'a mut Vec<TreeNode<Path>>, id: Path) -> Option<(&'a mut Vec<TreeNode<Path>>, usize)> {
    match nodes.iter().position(|node| node.id == id) {
        Some(index) => Some((nodes, index)),
        None => nodes.iter_mut().find_map(|node| siblings(&mut node.children, id)),
    }
}

fn find<'a>(nodes: &'a [TreeNode<Path>], id: Path) -> Option<&'a TreeNode<Path>> {
    nodes.iter().find_map(|node| if node.id == id { Some(node) } else { find(&node.children, id) })
}

/// A tree whose rows are dragged into folders, and above and below others.
fn dragged_tree(cx: &mut App) -> Entity<Tree<Path>> {
    let nodes = Rc::new(RefCell::new(modules()));
    let shown = nodes.clone();
    let drops = RowDrops::new(
        |_: &Path, other: &Path, _: &App| !other.contains('.'),
        // Not into itself.
        move |&row: &Path, &other: &Path, _, _: &App| find(&shown.borrow(), row).is_some_and(|node| find(&node.children, other).is_none()),
    );
    let tree = cx.new(|cx| {
        let layout = TreeLayout::from_theme(cx);
        let cell = move |row: &TreeRow<Path>, state: &CellState, cx: &App| {
            let theme = cx.theme();
            let selected = state.selected.then(|| current_theme::tree::forced_selection_foreground(theme)).flatten();
            let color = selected.unwrap_or_else(|| current_theme::tree::foreground(theme));
            ColoredCell::new(state.row_height).append(Fragment::new(row.id, color))
        };
        let mut tree = Tree::new(layout, move |row, state, _, cx| tree::paint_element(cell(row, &state, cx)), cx);
        tree.set_cell_width(move |row, window, cx| {
            cell(row, &CellState::measuring(row, layout.row_height), cx).preferred_width(window, cx)
        });
        tree.set_dragging(Dragging::rows(drops));
        tree.set_roots(modules(), cx);
        tree.set_expanded("src", true, cx);
        tree.set_expanded("editor", true, cx);
        tree.select(Some("main.rs"), cx);
        tree
    });
    cx.subscribe(&tree, move |tree, drop: &TreeDrop<Path>, cx| {
        let nodes = &mut *nodes.borrow_mut();
        let Some(moved) = siblings(nodes, drop.sources[0]).map(|(beside, index)| beside.remove(index)) else { return };
        let id = moved.id;
        if let Some((beside, index)) = siblings(nodes, drop.target) {
            match drop.place {
                DropPlace::On => beside[index].children.push(moved),
                DropPlace::Above => beside.insert(index, moved),
                DropPlace::Below => beside.insert(index + 1, moved),
            }
        }
        tree.update(cx, |tree, cx| {
            tree.set_roots(nodes.clone(), cx);
            if drop.place == DropPlace::On {
                tree.set_expanded(drop.target, true, cx);
            }
            tree.select(Some(id), cx);
        });
    })
    .detach();
    tree
}

/// A tree with `selected`, whose names can be edited.
fn edited_tree(selected: Path, cx: &mut App) -> Entity<Tree<Path>> {
    let names = Rc::new(RefCell::new(HashMap::from([("main.rs", String::from("a_long_name_of_a_file.rs"))])));
    let shown = names.clone();
    let name = Rc::new(move |path: Path| shown.borrow().get(path).cloned().unwrap_or_else(|| path.to_owned()));
    let tree = cx.new(|cx| {
        let layout = TreeLayout::from_theme(cx);
        let shown = name.clone();
        let cell = Rc::new(move |row: &TreeRow<Path>, state: &CellState, cx: &App| {
            let theme = cx.theme();
            let selected = state.selected.then(|| current_theme::tree::forced_selection_foreground(theme)).flatten();
            let color = selected.unwrap_or_else(|| current_theme::tree::foreground(theme));
            ColoredCell::new(state.row_height).icon(icon(row)).append(Fragment::new(shown(row.id), color))
        });
        let measured = cell.clone();
        let mut tree = Tree::new(layout, move |row, state, _, cx| tree::paint_element(cell(row, &state, cx)), cx);
        tree.set_cell_width(move |row, window, cx| {
            measured(row, &CellState::measuring(row, layout.row_height), cx).preferred_width(window, cx)
        });
        tree.set_editable(move |&path, _| Some(name(path)));
        let mut nodes = modules();
        nodes.pop();
        nodes.push(TreeNode::leaf("notes.txt"));
        tree.set_roots(nodes, cx);
        tree.set_expanded("src", true, cx);
        tree.set_expanded("editor", true, cx);
        tree.select(Some(selected), cx);
        tree
    });
    cx.subscribe(&tree, move |tree, event, cx| {
        if let TreeEvent::Edited { id, text } = event {
            names.borrow_mut().insert(id, text.clone());
            tree.update(cx, |_, cx| cx.notify());
        }
    })
    .detach();
    tree
}

/// The messages of a build, below the files they are about.
fn messages(icon_in_middle: bool, selected: usize, cx: &mut App) -> Entity<Tree<usize>> {
    let cell = move |icon: Option<&'static str>, prefix: &'static str, lines: &[&'static str]| MultilineCell {
        icon: icon.map(Into::into),
        prefix: prefix.into(),
        lines: lines.iter().map(|&line| line.into()).collect(),
        bold: icon.is_none(),
        icon_in_middle,
    };
    let (error, information) = (Some("expui/status/error.svg"), Some("expui/status/info.svg"));
    let cells = [
        cell(information, "", &["Compiling the project: 2 errors, 1 warning"]),
        cell(None, "", &["src/main.rs"]),
        cell(error, "Error:(12, 5)", &["cannot find value `count` in this scope"]),
        cell(
            error,
            "Error:(27, 18)",
            &["mismatched types:", "expected a reference to a string slice, found an integer", "", "help: consider borrowing here"],
        ),
        cell(None, "", &["src/lib.rs"]),
        cell(
            Some("expui/status/warning.svg"),
            "Warning:(3, 1)",
            &["unused import: `std::collections::a_very_long_name_that_has_no_spaces_to_break_at`"],
        ),
        cell(information, "", &["Finished"]),
    ];
    let roots = vec![
        TreeNode::leaf(0),
        TreeNode::branch(1, vec![TreeNode::leaf(2), TreeNode::leaf(3)]),
        TreeNode::branch(4, vec![TreeNode::leaf(5)]),
        TreeNode::leaf(6),
    ];
    cx.new(|cx| {
        let mut tree = Tree::new(TreeLayout::from_theme(cx), |_, _, _, _| tree::paint_nothing(), cx);
        tree.set_roots(roots, cx);
        multiline_cell::install(&mut tree, move |&index, _| cells[index].clone(), cx);
        tree.expand_all(cx);
        tree.select(Some(selected), cx);
        tree
    })
}

/// Has a combo box to edit the nodes with.
fn with_combo_box<T: jolt_ui::tree::TreeId>(tree: Entity<Tree<T>>, cx: &mut App) -> Entity<Tree<T>> {
    tree.update(cx, |tree, _| {
        tree.set_editor(|_, window, cx| {
            let combo = cx.new(|cx| {
                let mut combo = ComboBox::new(["Merge", "Rebase"].map(SharedString::from).to_vec(), 0, cx);
                combo.set_default_renderer();
                combo
            });
            let size = gpui::size(combo.read(cx).preferred_width(window, cx), combo_box::height(cx));
            let focus = combo.focus_handle(cx);
            let draw = Rc::new(move |size: gpui::Size<f32>, _: &mut Window, cx: &mut App| {
                combo.update(cx, |combo, _| combo.set_height(size.height));
                div().size_full().bg(current_theme::tree::background(cx.theme())).child(combo.clone()).into_any_element()
            });
            Some(NodeEditor { draw, focus, wants_escape: None, size, fills_view: false, on_stop: Box::new(|_| {}) })
        });
    });
    tree
}

/// A tree whose scroll bar marks some of its rows.
fn marked_tree(rows: usize, cx: &mut App) -> Entity<Tree<usize>> {
    cx.new(|cx| {
        let mut tree = Tree::new(
            TreeLayout::from_theme(cx),
            |row, state, _, cx| {
                let color = current_theme::tree::foreground(cx.theme());
                tree::paint_element(ColoredCell::new(state.row_height).append(Fragment::new(format!("Row {}", row.id), color)))
            },
            cx,
        );
        tree.set_roots((0..rows).map(TreeNode::leaf).collect(), cx);
        tree.set_error_stripes(|row, _, _| mark_of(*row), cx);
        tree
    })
}

fn mark_of(row: usize) -> Option<ErrorStripe> {
    let (red, yellow) = (Color::from_rgb(0xE05555), Color::from_rgb(0xEBC700));
    match row {
        3 | 12 | 200 | 398 => Some(ErrorStripe::new(red, 2)),
        13 | 21 | 100..=130 | 201 => Some(ErrorStripe::new(yellow, 1)),
        _ => None,
    }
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
    let dragged = [0; 2].map(|_| dragged_tree(cx));
    let busy = dragged_tree(cx);
    busy.update(cx, |tree, cx| tree.set_busy(true, cx));
    let edited = ["notes.txt", "main.rs", "editor"].map(|selected| edited_tree(selected, cx));
    let in_rows = with_combo_box(edited_tree("main.rs", cx), cx);
    let in_messages = with_combo_box(messages(false, 2, cx), cx);
    let marked = [30, 400].map(|rows| marked_tree(rows, cx));
    let built = [(false, 3), (false, 2), (true, 3)].map(|(icon_in_middle, selected)| messages(icon_in_middle, selected, cx));
    Content::new(move |window, cx| {
        let built_in = |index: usize, width: f32, height: f32| div().w(px(width)).h(px(height)).child(built[index].clone());
        let sized = |tree: &Entity<Tree<Path>>| div().w(px(260.)).h(px(190.)).child(tree.clone());
        let bordered = |tree: &Entity<Tree<Path>>| div().w(px(240.)).h(px(190.)).child(pane_border(tree.clone(), window, cx));
        let (into, between) = (bordered(&dragged[0]), bordered(&dragged[1]));
        vec![
            section(
                "Trees",
                vec![
                    focusable("One selected", sized(&regular)),
                    focusable("Several selected", sized(&several)),
                    focusable("Disabled", sized(&disabled)),
                    focusable("Empty", sized(&empty)),
                    focusable("Working out its nodes", bordered(&busy)),
                ],
            )
            .note("Type to search. A row cut off at the edge shows whole while the mouse is over it."),
            section(
                "Rows to drag",
                vec![
                    draggable("Into another", into).mouse_at(61., 106.).then_mouse_at(61., 37.),
                    draggable("Between others", between).mouse_at(61., 106.).then_mouse_at(61., 77.),
                ],
            )
            .note("A row dragged onto a folder goes into it, and onto another file above or below that."),
            section(
                "A name to edit",
                vec![
                    focusable("Short", bordered(&edited[0])).typed_keys(&["f2"]),
                    focusable("Long", bordered(&edited[1])).typed_keys(&["f2"]),
                    focusable("Of a folder", bordered(&edited[2])).typed_keys(&["f2", "end", "s", "enter"]),
                ],
            )
            .note("F2 edits the selected name. Enter keeps the new one; Escape or a press on a row doesn't."),
            section(
                "Another component to edit with",
                vec![
                    focusable("Rows of one height", bordered(&in_rows)).typed_keys(&["f2"]),
                    focusable("Rows of their own", div().w(px(300.)).h(px(260.)).child(in_messages.clone())).typed_keys(&["f2"]),
                ],
            )
            .note("F2 shows a combo box in place of the row. Where rows have heights of their own, the row gets the combo box's."),
            section(
                "Marks in the scroll bar",
                vec![
                    focusable("A few rows", div().w(px(240.)).h(px(190.)).child(marked[0].clone())),
                    focusable("Many rows", div().w(px(240.)).h(px(190.)).child(marked[1].clone())),
                ],
            )
            .note("Each mark is for a row, wherever that is. A click on a mark selects its row."),
            section(
                "Cells with several lines",
                vec![
                    focusable("Wide", built_in(0, 420., 260.)),
                    focusable("Narrow", built_in(1, 240., 330.)),
                    focusable("Icons in the middle", built_in(2, 300., 260.)),
                ],
            )
            .note("The texts go on in further lines where the tree is too narrow, and the rows are as high as they need."),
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
    let (regular, disabled, partly) = (new(true), new(false), new(true));
    partly.update(cx, |tree, cx| ["Types", "Variables", "Code vision"].map(|node| tree.set_node_enabled(node.into(), false, cx)));
    Content::new(move |_, _| {
        let sized = |tree: &Entity<CheckboxTree<SharedString>>| div().w(px(240.)).h(px(180.)).child(tree.clone());
        vec![section(
            "Trees of check boxes",
            vec![
                focusable("Regular", sized(&regular)),
                focusable("Disabled", sized(&disabled)),
                focusable("Boxes disabled", sized(&partly)),
            ],
        )]
    })
}

/// The files of the tree table: a name, a size and a kind.
const DETAILS: [[&str; 3]; 5] = [
    ["caret.rs", "12 KB", "Rust"],
    ["folding.rs", "8 KB", "Rust"],
    ["main.rs", "2 KB", "Rust"],
    ["features.md", "96 KB", "Markdown"],
    ["Cargo.toml", "1 KB", "TOML"],
];

pub fn tree_table(_: &mut Window, cx: &mut App) -> Content {
    /// The columns, of which the names' is the tree, by their place in `DETAILS`.
    const NAMES_FIRST: [usize; 3] = [0, 1, 2];
    const NAMES_SECOND: [usize; 3] = [1, 0, 2];
    fn text(name: Path, detail: usize) -> &'static str {
        let details = DETAILS.iter().find(|details| details[0] == name);
        if detail == 0 { name } else { details.map_or("", |details| details[detail]) }
    }
    let new = |details: [usize; 3], enabled: bool, cx: &mut App| {
        cx.new(|cx| {
            let columns = [TableColumn::new("Name", 180.), TableColumn::new("Size", 70.), TableColumn::new("Kind", 90.)];
            let columns = details.map(|detail| columns[detail].clone()).into();
            let cell = move |row: &TreeRow<Path>, column: usize, color, cx: &App| {
                let text = Fragment::new(text(row.id, details[column]), color);
                let cell = ColoredCell::new(TreeLayout::from_theme(cx).row_height).append(text);
                if details[column] == 0 { cell } else { cell.table_border() }
            };
            let mut table = TreeTable::new(
                columns,
                move |row, column, state, _, cx| {
                    let cell = cell(row, column, state.foreground, cx);
                    let cell = if details[column] == 0 { speed_search::highlight(cell, 0, state.speed_search.as_deref()) } else { cell };
                    tree::paint_element(cell)
                },
                cx,
            );
            table.set_cell_width(
                move |row, column, window, cx| {
                    cell(row, column, current_theme::table::foreground(cx.theme()), cx).preferred_width(window, cx)
                },
                cx,
            );
            table.set_tree_column(details.iter().position(|&detail| detail == 0).unwrap_or_default(), cx);
            table.set_search_text_expanding(|name| name.to_string(), cx);
            table.set_roots(modules(), cx);
            table.set_expanded(&"src", true, cx);
            table.set_expanded(&"editor", true, cx);
            table.select(Some(&"folding.rs"), cx);
            table.table().update(cx, |table, cx| table.set_enabled(enabled, cx));
            table
        })
    };
    let (regular, second, disabled) = (new(NAMES_FIRST, true, cx), new(NAMES_SECOND, true, cx), new(NAMES_FIRST, false, cx));
    Content::new(move |window, cx| {
        let sized = |table: &Entity<TreeTable<Path>>| div().w(px(340.)).h(px(220.)).child(pane_border(table.clone(), window, cx));
        let specimens = vec![
            focusable("With a header", sized(&regular)).mouse_at(100., 126.),
            focusable("In the second column", sized(&second)).mouse_at(100., 126.),
            focusable("Disabled", sized(&disabled)),
        ];
        vec![section("Columns beside a tree", specimens).note(
            "An arrow, a double click on a name, and Left and Right expand and collapse. A click with the menu key or Shift selects \
             several rows; Left and Right then go to one of them. Typing finds names in collapsed folders too.",
        )]
    })
}
