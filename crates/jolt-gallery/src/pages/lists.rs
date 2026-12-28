//! Lists and tables.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{App, AppContext as _, Context, Entity, ParentElement as _, Render, SharedString, Styled as _, Window, div, px};
use jolt_ui::check_box_list::{CheckBoxList, CheckItem, ItemChecked};
use jolt_ui::colored_text::{ColoredCell, Fragment};
use jolt_ui::editable_table::{CellKind, EditableModel, EditableTable};
use jolt_ui::elements_chooser::{Element, ElementsChooser};
use jolt_ui::jb_list::{self, JbList};
use jolt_ui::table::{self, CellState, Table, TableColumn, TableEvent, TableLook};
use jolt_ui::table_sorting::Sorting;
use jolt_ui::tree;
use jolt_ui::{ActiveTheme as _, current_theme, speed_search};

use crate::gallery::{Content, say};
use crate::specimen::{draggable, focusable, section, still};

const BRANCHES: [&str; 8] =
    ["master", "gallery", "feature/completion", "feature/a-branch-with-a-name-too-long-for-the-list", "fix/scroll", "v1", "v2", "v3"];

fn sized<V: Render>(width: f32, height: f32, view: &Entity<V>) -> gpui::Div {
    div().w(px(width)).h(px(height)).child(view.clone())
}

pub fn list(_: &mut Window, cx: &mut App) -> Content {
    fn branches(count: usize, change: impl FnOnce(JbList, &mut Context<JbList>) -> JbList, cx: &mut App) -> Entity<JbList> {
        cx.new(|cx| {
            let height = f32::from(current_theme::list::row_height(cx.theme()));
            let list = JbList::new(count, height, |row, _, cx| jb_list::paint_text(BRANCHES[row.item], row, cx), cx);
            let mut list = list.with_text(|item| BRANCHES[item].to_owned());
            list.set_cell_width(|row, window, cx| jb_list::text_width(BRANCHES[row.item], window, cx));
            change(list, cx)
        })
    }
    let regular = branches(BRANCHES.len(), |list, cx| list.with_first_selected(cx), cx);
    let filtered =
        branches(BRANCHES.len(), |list, cx| list.with_filter(|index| BRANCHES[index].to_owned(), cx).with_first_selected(cx), cx);
    let disabled = branches(
        3,
        |list, cx| {
            let mut list = list.with_first_selected(cx);
            list.set_enabled(false, cx);
            list
        },
        cx,
    );
    let empty = branches(0, |list, _| list.empty_text("No branches"), cx);
    let elements = [("Classes", "class"), ("Functions", "function"), ("Variables", "variable")];
    let elements = elements.map(|(text, icon)| Element {
        text: text.into(),
        icon: Some(format!("expui/nodes/{icon}.svg").into()),
        marked: text != "Variables",
    });
    let chooser = cx.new(|cx| ElementsChooser::new(elements.to_vec(), cx));
    let disabled_chooser = cx.new(|cx| {
        let mut chooser = ElementsChooser::new(elements.to_vec(), cx);
        chooser.set_enabled(false, cx);
        chooser
    });
    let boxes = |second: bool, cx: &mut App| {
        let names = ["Unused imports", "Missing return", "Long line", "A name that is too long for the width of the list", "Typo"];
        let items = names.into_iter().enumerate().map(|(index, name)| {
            let item = CheckItem { enabled: index != 2, ..CheckItem::new(name, index % 2 == 0) };
            if second { item.second(format!("group {index}")) } else { item }
        });
        let items = items.collect();
        let list = cx.new(|cx| CheckBoxList::new(items, |list, cx| list.with_default_border().with_first_selected(cx), cx));
        cx.subscribe(&list, move |_, ItemChecked(index, checked), cx| {
            say(format!("{} {}", if *checked { "Checked" } else { "Cleared" }, names[*index]), cx);
        })
        .detach();
        list
    };
    let (check_boxes, second_texts, disabled_boxes) = (boxes(false, cx), boxes(true, cx), boxes(false, cx));
    disabled_boxes.update(cx, |list, cx| list.set_enabled(false, cx));
    Content::new(move |_, _| {
        vec![
            section(
                "Lists",
                vec![
                    focusable("Regular", sized(240., 150., &regular)),
                    focusable("Typing filters it", sized(240., 150., &filtered)),
                    focusable("Disabled", sized(240., 150., &disabled)),
                    focusable("Empty", sized(240., 150., &empty)),
                ],
            ),
            section(
                "Elements to mark",
                vec![
                    focusable("Regular", sized(240., 150., &chooser)).typed("a"),
                    focusable("Disabled", sized(240., 150., &disabled_chooser)),
                ],
            ),
            section(
                "With check boxes",
                vec![
                    focusable("Regular", sized(380., 150., &check_boxes)),
                    focusable("Second texts", sized(380., 150., &second_texts)),
                    focusable("Disabled", sized(380., 150., &disabled_boxes)),
                ],
            ),
        ]
    })
}

const COMMITS: [[&str; 3]; 5] = [
    ["Show the components in a gallery", "me", "Today"],
    ["Give comparisons their keyboard shortcuts, and let the trees follow them", "me", "Yesterday"],
    ["Keep each file's place", "someone else", "24 Dec"],
    ["Fix the scroll bar", "me", "23 Dec"],
    ["First commit", "me", "15 Dec"],
];

fn commit_cell(row: usize, column: usize, state: CellState, _: &mut Window, cx: &mut App) -> tree::CellPainter {
    let cell = ColoredCell::new(Table::bordered_row_height(cx)).table_border();
    let cell = cell.append(Fragment::new(COMMITS[row][column], state.foreground));
    table::framed_cell(tree::paint_element(speed_search::highlight(cell, 1, state.speed_search.as_deref())), state.has_focus)
}

fn commit_width(row: usize, column: usize, window: &mut Window, cx: &mut App) -> f32 {
    let color = current_theme::table::foreground(cx.theme());
    ColoredCell::new(Table::bordered_row_height(cx))
        .table_border()
        .append(Fragment::new(COMMITS[row][column], color))
        .preferred_width(window, cx)
}

fn commits_look(cx: &App) -> TableLook {
    TableLook { row_height: Some(Table::bordered_row_height(cx)), ..Default::default() }
}

fn commits(rows: usize, change: impl FnOnce(&mut Table, &mut Context<Table>), cx: &mut App) -> Entity<Table> {
    let columns = vec![TableColumn::new("Subject", 260.), TableColumn::new("Author", 90.), TableColumn::new("Date", 70.)];
    cx.new(|cx| {
        let mut table = Table::new(columns, commit_cell, cx);
        table.set_look(commits_look(cx));
        table.set_cell_width(commit_width);
        table.set_search_cells(|row, column, _| COMMITS[row][column].to_owned());
        table.set_row_count(rows, cx);
        change(&mut table, cx);
        table
    })
}

/// The same commits, sorted by the subject and the author, and by the date if `dated`.
fn sorted_commits(dated: bool, by: Option<(usize, bool)>, cx: &mut App) -> Entity<Table> {
    commits(
        5,
        |table, cx| {
            let sorting =
                Sorting::new(move |column| column < 2 || dated, |column, row, other, _| COMMITS[row][column].cmp(COMMITS[other][column]));
            table.set_sorting(Some(by.map_or_else(|| sorting.clone(), |(column, descending)| sorting.clone().by(column, descending))), cx);
        },
        cx,
    )
}

/// The commits in an order that dragging changes.
fn dragged_commits(cx: &mut App) -> Entity<Table> {
    let order = Rc::new(RefCell::new([0, 1, 2, 3, 4]));
    let (shown, measured) = (order.clone(), order.clone());
    let table = commits(
        5,
        |table, cx| {
            table.set_renderer(move |row, column, state, window, cx| commit_cell(shown.borrow()[row], column, state, window, cx));
            table.set_cell_width(move |row, column, window, cx| commit_width(measured.borrow()[row], column, window, cx));
            table.set_row_dragging(|_, _, _| true);
            table.select(Some(1), cx);
        },
        cx,
    );
    cx.subscribe(&table, move |_, event: &TableEvent, _| {
        if let TableEvent::RowsExchanged(row, other) = *event {
            order.borrow_mut().swap(row, other);
        }
    })
    .detach();
    table
}

pub fn table(_: &mut Window, cx: &mut App) -> Content {
    let regular = commits(5, |table, cx| table.select(Some(0), cx), cx);
    let grid = commits(5, |table, cx| table.set_look(TableLook { grid: true, ..commits_look(cx) }), cx);
    let bare = commits(
        5,
        |table, cx| {
            table.set_look(TableLook { header: false, ..commits_look(cx) });
            table.select(Some(1), cx);
        },
        cx,
    );
    let disabled = commits(3, |table, cx| table.set_enabled(false, cx), cx);
    let empty = commits(0, |table, cx| table.set_empty_text("No commits", cx), cx);
    let (unsorted, sorted) = (sorted_commits(false, None, cx), sorted_commits(true, Some((0, false)), cx));
    let (descending, sorted_disabled) = (sorted_commits(true, Some((0, true)), cx), sorted_commits(true, Some((0, true)), cx));
    sorted_disabled.update(cx, |table, cx| table.set_enabled(false, cx));
    let narrow = sorted_commits(true, Some((2, false)), cx);
    narrow.update(cx, |table, cx| {
        let columns = [TableColumn::new("Subject", 260.), TableColumn::new("Author", 90.), TableColumn::new("Date", 40.).limits(40., 40.)];
        table.set_columns(columns.to_vec(), cx);
    });
    let dragged = dragged_commits(cx);
    Content::new(move |_, _| {
        vec![
            section(
                "Tables",
                vec![
                    focusable("Regular", sized(400., 170., &regular)),
                    focusable("With a grid", sized(400., 170., &grid)),
                    focusable("Without a header", sized(400., 170., &bare)),
                    focusable("Disabled", sized(400., 170., &disabled)),
                    focusable("Empty", sized(400., 170., &empty)),
                ],
            )
            .note(
                "Drag a name in a header to move its column and an edge to resize it. A double click on an edge fits the column. \
                 Typing searches the rows.",
            ),
            section(
                "Sorting",
                vec![
                    focusable("None", sized(400., 170., &unsorted)),
                    focusable("Sorted", sized(400., 170., &sorted)),
                    focusable("Sorted descending", sized(400., 170., &descending)),
                    focusable("Sorted disabled", sized(400., 170., &sorted_disabled)),
                    focusable("Narrow", sized(400., 170., &narrow)),
                ],
            )
            .note("A click on a name sorts the rows by its column, and another one turns them around. The first table can't be sorted by date."),
            section("Rows to drag", vec![draggable("Regular", sized(400., 170., &dragged)).mouse_at(30., 60.).then_mouse_at(30., 110.)])
                .note("Drag a row onto another one and the two change places."),
        ]
    })
}

/// Variables of a template: a name, an expression and whether to skip it.
struct Variables(Vec<(String, String, bool)>);

impl EditableModel for Variables {
    fn row_count(&self) -> usize {
        self.0.len()
    }

    fn kind(&self, column: usize) -> CellKind {
        match column {
            0 => CellKind::Text,
            1 => CellKind::Combo(["className()", "date()", "user()"].map(SharedString::from).to_vec()),
            _ => CellKind::CheckBox,
        }
    }

    fn text(&self, row: usize, column: usize) -> String {
        let (name, expression, _) = &self.0[row];
        if column == 0 { name.clone() } else { expression.clone() }
    }

    fn set_text(&mut self, row: usize, column: usize, text: String) {
        let (name, expression, _) = &mut self.0[row];
        *(if column == 0 { name } else { expression }) = text;
    }

    fn is_checked(&self, row: usize, _: usize) -> bool {
        self.0[row].2
    }

    fn set_checked(&mut self, row: usize, _: usize, checked: bool) {
        self.0[row].2 = checked;
    }

    fn exchange_rows(&mut self, row: usize, other: usize) {
        self.0.swap(row, other);
    }
}

pub fn editable_table(_: &mut Window, cx: &mut App) -> Content {
    let mut new = |enabled: bool| {
        let rows = [("NAME", "className()", false), ("DATE", "date()", true), ("USER", "user()", true)];
        let rows = rows.map(|(name, expression, skipped)| (name.to_owned(), expression.to_owned(), skipped));
        let model = Rc::new(RefCell::new(Variables(rows.to_vec())));
        let columns = vec![TableColumn::new("Name", 100.), TableColumn::new("Expression", 160.), TableColumn::new("Skip", 60.)];
        cx.new(|cx| {
            let height = Table::row_height(cx);
            let mut table = EditableTable::new(columns, model, height, cx);
            table.set_enabled(enabled, cx);
            table.set_row_dragging(cx);
            table
        })
    };
    let (regular, disabled) = (new(true), new(false));
    Content::new(move |_, _| {
        vec![
            section(
                "Tables to edit",
                vec![focusable("Regular", sized(340., 130., &regular)), still("Disabled", sized(340., 130., &disabled))],
            )
            .note("A click on a cell edits it: a text, a text with choices, or a check box. The rows can be dragged."),
        ]
    })
}
