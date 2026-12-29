//! Lists and tables.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Window, div, px,
};
use jolt_ui::badge::Badge;
use jolt_ui::check_box_list::{CheckBoxList, CheckItem, ItemChecked};
use jolt_ui::checkbox::{self, CheckBox};
use jolt_ui::colored_text::{CellFont, ColoredCell, Fragment};
use jolt_ui::editable_table::{CellCombo, CellKind, CellList, CellLook, CellValue, EditableModel, EditableTable, Wrong};
use jolt_ui::elements_chooser::{Element, ElementsChooser};
use jolt_ui::form::{self, BorderedField};
use jolt_ui::jb_list::{self, ItemDropped, ItemsExchanged, JbList, ListRow};
use jolt_ui::lcr_row::{Align, LcrRow, RowState};
use jolt_ui::order_panel::{EntryChecked, OrderEntry, OrderPanel};
use jolt_ui::row_table::{self, RowEditor, RowTable, RowTableModel, code_row, labeled, labeled_height};
use jolt_ui::table::{self, CellState, Table, TableColumn, TableEvent, TableLook};
use jolt_ui::table_sorting::Sorting;
use jolt_ui::text_field::TextField;
use jolt_ui::tree::{self, CellPainter};
use jolt_ui::{ActiveTheme as _, DropPlace, FontMetrics, RowDrops, current_theme, speed_search};

use super::sized;
use crate::gallery::{Content, say};
use crate::specimen::{draggable, focusable, opens, section, still};

const BRANCHES: [&str; 8] =
    ["master", "gallery", "feature/completion", "feature/a-branch-with-a-name-too-long-for-the-list", "fix/scroll", "v1", "v2", "v3"];

fn badge_row(index: usize, state: RowState, cx: &App) -> LcrRow {
    let badge = match index {
        0 => Badge::new_badge(cx),
        1 => Badge::alpha(cx),
        2 => Badge::beta(cx),
        3 => Badge::trial(cx),
        4 => Badge::free(cx),
        _ => Badge::beta(cx).enabled(false),
    };
    LcrRow::new(state, cx).text(format!("Item {index}")).icon(badge)
}

const ROWS_OF_CELLS: usize = 11;

/// A row with every kind of cell, by its index.
fn row_of_cells(index: usize, state: RowState, cx: &App) -> LcrRow {
    const SETTINGS: &str = "expui/general/settings.svg";
    const FILTER: &str = "expui/general/filter.svg";
    let theme = cx.theme();
    let row = LcrRow::new(state, cx);
    let color = row.foreground();
    match index {
        0 => row.text("With a badge").icon(Badge::beta(cx)),
        1 => row.icon(SETTINGS).text("With an icon").gray("and gray"),
        2 => row.icon(FILTER).text("At both ends").gray("at the end").align(Align::Right).icon(SETTINGS),
        3 => row.text("Left").text("centered").align(Align::Center).text("right"),
        4 => row.text("A switch").align(Align::Left).switch(true),
        5 => row.text("Off, two aligned").align(Align::Left).switch(false).align(Align::Right),
        6 => row
            .fragment(Fragment::bold("Fonts:", color))
            .text("fn main()")
            .font(CellFont::editor(cx).sized(px(16.)))
            .text("small")
            .font(CellFont::label(jolt_ui::fonts::small_font_size(theme.ui_font_size), cx)),
        7 => row.text("No").no_gap().text("Gap").icon(Badge::new_badge(cx)).no_gap().icon("expui/general/add.svg"),
        // The second one is selected in the list for it.
        9 | 10 => {
            let red = theme.color_or("Label.errorForeground", 0xDB5C5C);
            row.fragment(Fragment::new("problem.rs", color).wave(red)).matches(&[0..4]).gray("src")
        }
        _ => row.text("Found in this text").matches(&[0..3, 9..13]).fragment(Fragment::new("struck out", color).strikeout(true)),
    }
}

/// A list of `count` rows that `row` makes, the one at `selected` selected.
fn rows(count: usize, selected: usize, is_enabled: bool, row: fn(usize, RowState, &App) -> LcrRow, cx: &mut App) -> Entity<JbList> {
    cx.new(|cx| {
        let mut list = LcrRow::list(count, row, cx);
        list.set_enabled(is_enabled, cx);
        list.select(Some(selected), cx);
        list
    })
}

fn colored_row(index: usize, state: RowState, cx: &App) -> LcrRow {
    let color = |light, dark| gpui::Hsla::from(gpui::rgb(if cx.theme().is_dark() { dark } else { light }));
    let row = LcrRow::new(state, cx).text(["Its own background", "Its own selection", "Both"][index]);
    let row = if index != 1 { row.background(color(0xFFF6DE, 0x3D3223)) } else { row };
    if index != 0 { row.selection_color(color(0xC5E5CC, 0x375239)) } else { row }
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
    let [tall, paged] = [(); 2].map(|()| tall_rows(cx));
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
    let busy = branches(
        3,
        |mut list, cx| {
            list.set_busy(true, cx);
            list
        },
        cx,
    );
    let dragged = dragged_branches(cx);
    let elements = [("Classes", "class"), ("Functions", "function"), ("Variables", "variable")];
    let elements = elements.map(|(text, icon)| Element {
        text: text.into(),
        icon: Some(format!("expui/nodes/{icon}.svg").into()),
        marked: text != "Variables",
        ..Default::default()
    });
    let chooser = cx.new(|cx| ElementsChooser::new(elements.to_vec(), cx));
    let disabled_chooser = cx.new(|cx| {
        let mut chooser = ElementsChooser::new(elements.to_vec(), cx);
        chooser.set_enabled(false, cx);
        chooser
    });
    let [blue, red, green] = [0x3574F0, 0xDB5C5C, 0x4E8052].map(|color| Some(gpui::rgb(color).into()));
    let looks = [
        ("app", Some("/src/app"), None, None),
        ("lib", Some("/src/lib"), blue, None),
        ("missing", None, red, None),
        ("tests", Some("/tests"), None, green),
        ("docs", Some("/docs"), blue, green),
    ];
    let looks = looks.map(|(text, location, color, background)| Element {
        text: text.into(),
        icon: location.map(|_| "expui/nodes/class.svg".into()),
        marked: text != "docs",
        location: location.map(Into::into),
        color,
        background,
    });
    let [looks, selected_looks, disabled_looks] = [0, 1, 2].map(|state| {
        cx.new(|cx| {
            let mut chooser = ElementsChooser::new(looks.to_vec(), cx);
            match state {
                1 => chooser.select(&[1, 3], cx),
                2 => chooser.set_enabled(false, cx),
                _ => {}
            }
            chooser
        })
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
    let badges = rows(6, 1, true, badge_row, cx);
    let dropped = [0; 2].map(|_| dropped_branches(cx));
    let cells = rows(ROWS_OF_CELLS, 10, true, row_of_cells, cx);
    let colored = [1, 2].map(|selected| rows(3, selected, true, colored_row, cx));
    let narrow_cells = rows(ROWS_OF_CELLS, 2, true, row_of_cells, cx);
    // The rows are cut off instead of scrolled.
    narrow_cells.update(cx, |list, _| list.set_cell_width(|_, _, _| 0.));
    let disabled_cells = rows(ROWS_OF_CELLS, 2, false, row_of_cells, cx);
    Content::new(move |_, _| {
        vec![
            section(
                "Lists",
                vec![
                    focusable("Regular", sized(240., 150., &regular)),
                    focusable("Typing filters it", sized(240., 150., &filtered)),
                    focusable("Disabled", sized(240., 150., &disabled)),
                    focusable("Empty", sized(240., 150., &empty)),
                    still("Working out its items", sized(240., 150., &busy)),
                    focusable("With badges", sized(240., 154., &badges)),
                ],
            ),
            section(
                "Rows to drag",
                vec![
                    draggable("Regular", sized(240., 150., &dragged)).mouse_at(30., 34.).then_mouse_at(30., 80.),
                    draggable("Into another", sized(240., 150., &dropped[0])).mouse_at(30., 34.).then_mouse_at(30., 61.),
                    draggable("Between others", sized(240., 150., &dropped[1])).mouse_at(30., 34.).then_mouse_at(30., 91.),
                ],
            )
            .note("In the first list a row dragged onto another one changes places with it. In the others it goes above or below, or into the third."),
            section("Rows of several heights", vec![focusable("Regular", sized(240., 200., &tall)), focusable("A page down", sized(240., 200., &paged)).typed_keys(&["pagedown"])])
                .note("Each row is as high as what is in it. The keys that go further than the list shows put a whole row at its top."),
            section(
                "Rows of cells",
                vec![
                    focusable("Regular", sized(300., 226., &cells)),
                    focusable("Too narrow", sized(130., 226., &narrow_cells)),
                    focusable("Disabled", sized(300., 226., &disabled_cells)),
                    focusable("Colors", sized(200., 82., &colored[0])),
                    focusable("Colors, both", sized(200., 82., &colored[1])),
                ],
            ),
            section(
                "Elements to mark",
                vec![
                    focusable("Regular", sized(240., 150., &chooser)).typed("a"),
                    focusable("Disabled", sized(240., 150., &disabled_chooser)),
                    focusable("With locations and colors", sized(240., 150., &looks)).mouse_at(60., 87.).typed("s"),
                    focusable("With locations and colors, selected", sized(240., 150., &selected_looks)),
                    focusable("With locations and colors, disabled", sized(240., 150., &disabled_looks)),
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

/// Branches in an order that dragging changes.
fn dragged_branches(cx: &mut App) -> Entity<JbList> {
    let order = Rc::new(RefCell::new([0, 1, 2, 4]));
    let (shown, text) = (order.clone(), order.clone());
    let list = cx.new(|cx| {
        let height = f32::from(current_theme::list::row_height(cx.theme()));
        let list = JbList::new(4, height, move |row, _, cx| jb_list::paint_text(BRANCHES[shown.borrow()[row.item]], row, cx), cx);
        let mut list = list.with_text(move |item| BRANCHES[text.borrow()[item]].to_owned()).with_panel_rows().with_first_selected(cx);
        list.set_row_dragging(|_, _, _| true);
        list
    });
    cx.subscribe(&list, move |_, ItemsExchanged(row, other), _| order.borrow_mut().swap(*row, *other)).detach();
    list
}

/// A list whose rows have heights of their own.
fn tall_rows(cx: &mut App) -> Entity<JbList> {
    const HEIGHTS: [f32; 6] = [20., 40., 64., 30., 24., 52.];
    let height = |item: usize| HEIGHTS[item % HEIGHTS.len()];
    cx.new(|cx| {
        let paint = move |row: &ListRow, _: &mut Window, cx: &mut App| -> CellPainter {
            let theme = cx.theme();
            let color = match row.is_selected {
                true => jb_list::list_selection_foreground(theme),
                false => theme.color_or("List.foreground", 0xDFE1E5),
            };
            let text = format!("Row {}, {} high", row.item + 1, height(row.item));
            let least = f32::from(current_theme::list::row_height(theme));
            let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
            let baseline = metrics.label_baseline(0, height(row.item).max(least) as i32);
            let size = theme.ui_font_size;
            Rc::new(move |_, cx| {
                div().relative().size_full().child(form::text_at(text.clone(), 12., baseline, size, color, cx)).into_any_element()
            })
        };
        let mut list = JbList::new(14, 0., paint, cx);
        list.set_row_heights(move |item, _| height(item));
        list.select(Some(1), cx);
        list
    })
}

/// Puts what is at `row` above or below what is at `other`, and says where it is then.
fn move_beside(order: &mut Vec<usize>, row: usize, other: usize, place: DropPlace) -> usize {
    let moved = order.remove(row);
    let to = other - usize::from(row < other) + usize::from(place == DropPlace::Below);
    order.insert(to, moved);
    to
}

/// Rows that go into the one that `is_into`, above and below others, but not beside the first one or where they are.
fn drops_into(is_into: impl Fn(usize) -> bool + 'static) -> RowDrops<usize> {
    RowDrops::new(
        move |_, &other, _| is_into(other),
        |&row, &other, place, _| match place {
            DropPlace::On => other > 0,
            DropPlace::Above => other > 0 && row + 1 != other,
            DropPlace::Below => other > 0 && row != other + 1,
        },
    )
}

/// Branches that are dragged into the third one, and above and below others.
fn dropped_branches(cx: &mut App) -> Entity<JbList> {
    let order = Rc::new(RefCell::new(vec![0, 1, 2, 4]));
    let (shown, text, into) = (order.clone(), order.clone(), order.clone());
    let list = cx.new(|cx| {
        let height = f32::from(current_theme::list::row_height(cx.theme()));
        let list = JbList::new(4, height, move |row, _, cx| jb_list::paint_text(BRANCHES[shown.borrow()[row.item]], row, cx), cx);
        let mut list = list.with_text(move |item| BRANCHES[text.borrow()[item]].to_owned()).with_panel_rows().with_first_selected(cx);
        list.set_row_drops(drops_into(move |other| into.borrow()[other] == 2));
        list.select(Some(1), cx);
        list
    });
    cx.subscribe(&list, move |list, &ItemDropped { item, other, place }, cx| {
        let name = |item: usize| BRANCHES[order.borrow()[item]];
        if place == DropPlace::On {
            say(format!("Dropped {} into {}", name(item), name(other)), cx);
        } else {
            let to = move_beside(&mut order.borrow_mut(), item, other, place);
            list.update(cx, |list, cx| list.select(Some(to), cx));
        }
    })
    .detach();
    list
}

/// Commits that are dragged into the fourth one, and above and below others.
fn dropped_commits(cx: &mut App) -> Entity<Table> {
    let order = Rc::new(RefCell::new(vec![0, 1, 2, 3, 4]));
    let (shown, measured, into) = (order.clone(), order.clone(), order.clone());
    let table = commits(
        5,
        |table, cx| {
            table.set_renderer(move |row, column, state, window, cx| commit_cell(shown.borrow()[row], column, state, window, cx));
            table.set_cell_width(move |row, column, window, cx| commit_width(measured.borrow()[row], column, window, cx));
            table.set_row_drops(drops_into(move |other| into.borrow()[other] == 3));
            table.select(Some(1), cx);
        },
        cx,
    );
    cx.subscribe(&table, move |table, event: &TableEvent, cx| {
        let TableEvent::RowDropped { row, other, place } = *event else { return };
        let name = |row: usize| COMMITS[order.borrow()[row]][0];
        if place == DropPlace::On {
            say(format!("Dropped \"{}\" into \"{}\"", name(row), name(other)), cx);
        } else {
            let to = move_beside(&mut order.borrow_mut(), row, other, place);
            table.update(cx, |table, cx| table.select(Some(to), cx));
        }
    })
    .detach();
    table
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
    let busy = commits(3, |table, cx| table.set_busy(true, cx), cx);
    let (unsorted, sorted) = (sorted_commits(false, None, cx), sorted_commits(true, Some((0, false)), cx));
    let (descending, sorted_disabled) = (sorted_commits(true, Some((0, true)), cx), sorted_commits(true, Some((0, true)), cx));
    sorted_disabled.update(cx, |table, cx| table.set_enabled(false, cx));
    let narrow = sorted_commits(true, Some((2, false)), cx);
    narrow.update(cx, |table, cx| {
        let columns = [TableColumn::new("Subject", 260.), TableColumn::new("Author", 90.), TableColumn::new("Date", 40.).limits(40., 40.)];
        table.set_columns(columns.to_vec(), cx);
    });
    let dragged = dragged_commits(cx);
    let dropped = [0; 2].map(|_| dropped_commits(cx));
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
                    still("Working out its rows", sized(400., 170., &busy)),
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
            section(
                "Rows to drag",
                vec![
                    draggable("Regular", sized(400., 170., &dragged)).mouse_at(30., 60.).then_mouse_at(30., 110.),
                    draggable("Into another", sized(400., 170., &dropped[0])).mouse_at(30., 60.).then_mouse_at(30., 114.),
                    draggable("Between others", sized(400., 170., &dropped[1])).mouse_at(30., 60.).then_mouse_at(30., 98.),
                ],
            )
            .note("In the first table a row dragged onto another one changes places with it. In the others it goes above or below, or into the fourth."),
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
            1 => CellKind::Combo(
                CellCombo::new(["className()", "date()", "user()"].map(SharedString::from).to_vec()).editable().without_border(),
            ),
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

pub fn editable_table(window: &mut Window, cx: &mut App) -> Content {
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
    let height = EditableTable::editor_row_height(cx);
    let [names, error, warning, changed, lists, icons] = [3, 1, 2, 1, 1, 1].map(|selected| dependencies(selected, height, cx));
    let low = dependencies(3, Table::row_height(cx), cx);
    let parameters = parameters(cx);
    let functions = || CellCombo::new(["className()", "date()", "user()"].map(SharedString::from).to_vec());
    let (high, low_row) = (30., Table::row_height(cx));
    let boxes = [
        (functions().editable(), None, low_row),
        (functions().editable(), Some(false), low_row),
        (functions().editable(), Some(true), low_row),
        (functions(), None, low_row),
        (functions(), Some(false), low_row),
        (functions().editable(), None, high),
        (functions(), None, high),
        (functions().editable().without_border(), None, low_row),
        (functions().without_border(), None, low_row),
        (functions().without_border(), None, high),
        (functions(), None, low_row),
        (functions().editable(), None, low_row),
    ];
    let boxes = boxes.map(|(combo, wrong, height)| expressions(combo, wrong, height, cx));
    let over = [false, true, false].map(|is_wide| methods(is_wide, cx));
    let entries = || {
        let entry =
            |(text, checked): (&'static str, bool)| OrderEntry { is_checkable: text != "Default Keymap", ..OrderEntry::new(text, checked) };
        [("Code Style", false), ("Debugger", true), ("Default Keymap", false), ("Version Control", true)].map(entry)
    };
    let to_tick = [false, false, true, false].map(|header| {
        let panel = cx.new(|cx| {
            let mut panel = if header { OrderPanel::with_header(None, window, cx) } else { OrderPanel::new(cx) };
            panel.add_all(entries(), cx);
            panel
        });
        cx.subscribe(&panel, move |_, EntryChecked(row, checked), cx| {
            say(format!("{} {}", if *checked { "Ticked" } else { "Cleared" }, entries()[*row].text), cx);
        })
        .detach();
        panel
    });
    for panel in &to_tick[1..3] {
        panel.read(cx).table().clone().update(cx, |table, cx| table.rows_changed_to(&[0, 1], cx));
    }
    Content::new(move |_, _| {
        let table = |table: &Entity<EditableTable>| sized(400., 150., table);
        let to_tick = |index: usize| sized(300., 140., &to_tick[index]);
        let boxed = |index: usize| sized(300., 120., &boxes[index]);
        vec![
            section(
                "Tables to edit",
                vec![focusable("Regular", sized(340., 130., &regular)), still("Disabled", sized(340., 130., &disabled))],
            )
            .note("A click on a cell edits it: a text, a text with choices, or a check box. The rows can be dragged."),
            section(
                "Messages and lists in cells",
                vec![
                    focusable("Regular", table(&names)).mouse_at(30., 62.),
                    still("Low rows", table(&low)),
                    focusable("An error", table(&error)).typed_keys(&["f2"]),
                    focusable("A warning", table(&warning)).typed_keys(&["f2"]),
                    focusable("Changed", table(&changed)).typed_keys(&["f2", "n", "e", "w"]),
                    opens("A list", table(&lists)).mouse_at(170., 62.),
                    opens("Icons in the list", table(&icons)).mouse_at(300., 62.),
                ],
            )
            .note(
                "A name that is missing or has a blank gets an icon. What is wrong with it shows while the mouse is over the cell, and as it \
                 is edited until it changes. The other columns open a list.",
            ),
            section(
                "A list over the cell",
                vec![
                    focusable("Cells", sized(300., 120., &over[2])).mouse_at(50., 110.).typed_keys(&["f2"]),
                    opens("Regular", sized(300., 120., &over[0])).mouse_at(150., 56.),
                    opens("As wide as the cell", sized(300., 120., &over[1])).mouse_at(150., 56.),
                ],
            )
            .note("A click opens the list, which has the focus and a tick at the cell's value. The cell is empty meanwhile."),
            section(
                "Boxes in cells",
                vec![
                    focusable("A text", boxed(0)).typed_keys(&["f2"]),
                    focusable("An error", boxed(1)).typed_keys(&["f2"]),
                    focusable("A warning", boxed(2)).typed_keys(&["f2"]),
                    focusable("A choice", boxed(3)).typed_keys(&["f2"]),
                    focusable("A wrong choice", boxed(4)).typed_keys(&["f2"]),
                    focusable("High rows", boxed(5)).typed_keys(&["f2"]),
                    focusable("High choices", boxed(6)).typed_keys(&["f2"]),
                    focusable("Without a border", boxed(7)).typed_keys(&["f2"]),
                    focusable("A choice without a border", boxed(8)).typed_keys(&["f2"]),
                    focusable("High choices without a border", boxed(9)).typed_keys(&["f2"]),
                    opens("A list to choose from", boxed(10)).mouse_at(200., 52.),
                    opens("A list for a text", boxed(11)).mouse_at(286., 52.),
                ],
            )
            .note(
                "A click edits an expression, and opens the list of one that can only be chosen. Choosing a value ends the editing. The \
                 border shows the focus, or that the function date() is wrong.",
            ),
            section(
                "Rows that open into editors",
                vec![focusable("Rows", sized(400., 260., &parameters)).mouse_at(200., 11.).typed_keys(&["enter"])],
            )
            .note(
                "A click or Enter opens a row, Enter again closes it and goes to the next. Escape gives the old texts back, and removes an \
                 empty row.",
            ),
            section(
                "Rows to tick",
                vec![
                    still("Without a header", to_tick(0)),
                    focusable("Several selected", to_tick(1)).mouse_at(200., 130.),
                    focusable("On a box", to_tick(3)).typed_keys(&["down", "down"]).mouse_at(200., 130.),
                    focusable("With a header", to_tick(2)).mouse_at(200., 136.).typed_keys(&["space"]),
                ],
            )
            .note("Space ticks all selected entries, or clears them. The third entry can't be changed, and nothing is while it is selected."),
        ]
    })
}

/// Names with a function each, which a box edits. `wrong` is whether date() is one to warn of only.
struct Expressions {
    rows: [[String; 2]; 3],
    combo: CellCombo,
    wrong: Option<bool>,
}

impl EditableModel for Expressions {
    fn row_count(&self) -> usize {
        self.rows.len()
    }

    fn kind(&self, column: usize) -> CellKind {
        if column == 0 { CellKind::Text } else { CellKind::Combo(self.combo.clone()) }
    }

    fn text(&self, row: usize, column: usize) -> String {
        self.rows[row][column].clone()
    }

    fn set_text(&mut self, row: usize, column: usize, text: String) {
        self.rows[row][column] = text;
    }

    fn validate(&self, _: usize, _: usize, text: &str) -> Option<Wrong> {
        self.wrong.filter(|_| text == "date()").map(|warning| ("The function date() is no longer there".into(), warning))
    }

    fn validates_typed(&self, _: usize) -> bool {
        true
    }
}

fn expressions(combo: CellCombo, wrong: Option<bool>, height: f32, cx: &mut App) -> Entity<EditableTable> {
    let rows = [["NAME", "className()"], ["DATE", "date()"], ["USER", "user()"]].map(|row| row.map(str::to_owned));
    let model = Rc::new(RefCell::new(Expressions { rows, combo, wrong }));
    let columns = vec![TableColumn::new("Name", 100.), TableColumn::new("Expression", 200.)];
    cx.new(|cx| {
        let table = EditableTable::new(columns, model, height, cx);
        table.table().update(cx, |table, cx| {
            table.select(Some(1), cx);
            table.set_selected_column(Some(1));
        });
        table
    })
}

/// The parameters of a method: a type, a name and a default value.
struct Parameters(Rc<RefCell<Vec<[String; 3]>>>);

/// Edits one of them.
struct ParameterEditor {
    fields: [Entity<TextField>; 3],
    /// The first one has no default value.
    has_value: bool,
    any: (bool, FocusHandle),
    width: f32,
}

impl Render for ParameterEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let half = self.width / 2.;
        let [kind, name, value] = self.fields.clone().map(|field| BorderedField::new(field, half));
        let toggle = cx.listener(|this, checked: &bool, _, cx| {
            this.any.0 = *checked;
            cx.notify();
        });
        let any = CheckBox::new("any", "Use any variable", self.any.0)
            .small()
            .focus_handle(self.any.1.clone())
            .on_toggle(move |checked, window, cx| toggle(&checked, window, cx));
        // The box in the middle of the field's height.
        let any = div().h(px(form::field_height(cx))).pt(px((form::field_height(cx) - checkbox::ICON_SIZE) / 2.)).child(any);
        let first = div().flex().child(labeled("Type:", kind, half, cx)).child(labeled("Name:", name, half, cx));
        let second = div().flex().child(labeled("Default value:", value, half, cx)).child(labeled(" ", any, half, cx));
        div().child(first).children(self.has_value.then_some(second))
    }
}

impl RowTableModel for Parameters {
    fn row_count(&self) -> usize {
        self.0.borrow().len()
    }

    fn painter(&self, row: usize, state: &CellState, cx: &App) -> CellPainter {
        let [kind, name, value] = &self.0.borrow()[row];
        let value = if value.is_empty() { String::new() } else { format!(" // Default value: {value}") };
        code_row(format!(" {kind} {name}{value}"), state, cx)
    }

    fn editor(&self, row: usize, width: f32, pressed: Option<f32>, _: &mut Window, cx: &mut App) -> RowEditor {
        let fields = self.0.borrow()[row].clone().map(|text| {
            cx.new(|cx| {
                let mut field = TextField::new(cx);
                field.set_text(&text, cx);
                field.move_to_end(cx);
                field
            })
        });
        let any = cx.focus_handle();
        let (rows, has_value, entered) = (self.0.clone(), row > 0, fields.clone());
        let mut focusable: Vec<FocusHandle> = fields.iter().map(|field| field.focus_handle(cx)).chain([any.clone()]).collect();
        focusable.truncate(if has_value { 4 } else { 2 });
        let line = labeled_height(form::field_height(cx), cx);
        RowEditor {
            view: cx.new(|_| ParameterEditor { fields, has_value, any: (false, any), width }).into(),
            height: if has_value { 2. * line } else { line },
            focusable,
            preferred: usize::from(pressed.is_some_and(|x| x >= 80.)),
            accept: Rc::new(move |cx| rows.borrow_mut()[row] = entered.clone().map(|field| field.read(cx).text().to_owned())),
        }
    }

    fn is_empty(&self, row: usize) -> bool {
        self.0.borrow()[row][..2].iter().all(String::is_empty)
    }

    fn remove_row(&mut self, row: usize) {
        self.0.borrow_mut().remove(row);
    }
}

fn parameters(cx: &mut App) -> Entity<RowTable> {
    let rows = [["String", "name", ""], ["int", "count", "0"], ["", "", ""], ["boolean", "a_name_too_long_for_the_row", "false"]];
    let rows = Parameters(Rc::new(RefCell::new(rows.map(|row| row.map(str::to_owned)).to_vec())));
    cx.new(|cx| {
        let table = RowTable::new(Rc::new(RefCell::new(rows)), 400., row_table::code_row_height(cx), cx);
        table.table().update(cx, |table, cx| table.select(Some(1), cx));
        table
    })
}

/// Modules that a project needs: a name, a scope and how bad it is when one is missing.
struct Dependencies(Vec<[String; 3]>);

impl EditableModel for Dependencies {
    fn row_count(&self) -> usize {
        self.0.len()
    }

    fn kind(&self, column: usize) -> CellKind {
        let list = match column {
            0 => return CellKind::Text,
            1 => CellList::new(["Compile", "Runtime", "Test", "Provided"].map(CellValue::new)),
            _ => {
                let warning = |text| CellValue::new(text).icon("expui/status/warning.svg");
                CellList::new([
                    CellValue::new("Error").icon("expui/status/error.svg"),
                    warning("Warning"),
                    warning("Weak Warning"),
                    CellValue::new("Edit severities...").separated(""),
                ])
            }
        };
        CellKind::List(Rc::new(list.with_click_count(1)))
    }

    fn text(&self, row: usize, column: usize) -> String {
        self.0[row][column].clone()
    }

    fn set_text(&mut self, row: usize, column: usize, text: String) {
        self.0[row][column] = text;
    }

    fn validate(&self, _: usize, _: usize, text: &str) -> Option<Wrong> {
        match text {
            "" => Some(("A name is needed".into(), false)),
            _ => text.contains(' ').then(|| ("Names with blanks are hard to type".into(), true)),
        }
    }
}

/// Methods with who may call them.
struct Methods {
    rows: Vec<[String; 2]>,
    is_wide: bool,
}

impl EditableModel for Methods {
    fn row_count(&self) -> usize {
        self.rows.len()
    }

    fn kind(&self, column: usize) -> CellKind {
        if column == 0 {
            return CellKind::Text;
        }
        let list = CellList::over_cell(["public", "protected", "package-private", "private"].map(CellValue::new), CellLook::Label);
        CellKind::List(Rc::new(if self.is_wide { list.as_wide_as_cell() } else { list }))
    }

    fn text(&self, row: usize, column: usize) -> String {
        self.rows[row][column].clone()
    }

    fn set_text(&mut self, row: usize, column: usize, text: String) {
        self.rows[row][column] = text;
    }
}

/// A table of them, the second one selected.
fn methods(is_wide: bool, cx: &mut App) -> Entity<EditableTable> {
    let rows = [["open", "public"], ["close", "private"], ["the_name_of_a_long_one", "package-private"]];
    let model = Rc::new(RefCell::new(Methods { rows: rows.map(|row| row.map(str::to_owned)).to_vec(), is_wide }));
    let columns = vec![TableColumn::new("Name", 100.), TableColumn::new("Visibility", 200.)];
    cx.new(|cx| {
        let table = EditableTable::new(columns, model, Table::row_height(cx), cx);
        table.table().update(cx, |table, cx| {
            table.select(Some(1), cx);
            table.set_selected_column(Some(1));
        });
        table
    })
}

/// A table of them with one selected.
fn dependencies(selected: usize, row_height: f32, cx: &mut App) -> Entity<EditableTable> {
    let rows = [
        ["core", "Compile", "Error"],
        ["", "Runtime", "Warning"],
        ["two words", "Test", "Error"],
        ["a_name_too_long_for_its_column", "Provided", "Weak Warning"],
    ];
    let model = Rc::new(RefCell::new(Dependencies(rows.map(|row| row.map(str::to_owned)).to_vec())));
    let columns = vec![TableColumn::new("Name", 140.), TableColumn::new("Scope", 120.), TableColumn::new("Severity", 140.)];
    cx.new(|cx| {
        let table = EditableTable::new(columns, model, row_height, cx);
        table.table().update(cx, |table, cx| {
            table.select(Some(selected), cx);
            table.set_selected_column(Some(0));
        });
        table
    })
}
