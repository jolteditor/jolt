//! What is typed into.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, FocusHandle, Focusable as _, FontWeight, IntoElement, ParentElement as _, Pixels,
    SharedString, Styled as _, Window, div, point, px,
};
use jolt_theme::Color;
use jolt_ui::browse_field::{Browse, BrowseField};
use jolt_ui::button::Button;
use jolt_ui::calendar_pane::CalendarPane;
use jolt_ui::check_box_with_color::CheckBoxWithColor;
use jolt_ui::color_chooser::{ColorChooser, ColorChooserOptions};
use jolt_ui::color_panel::ColorPanel;
use jolt_ui::color_picker::ColorPickerSettings;
use jolt_ui::color_selection::{ColorSelection, NamedColor};
use jolt_ui::date_picker::DatePicker;
use jolt_ui::expandable_field::{ExpandableField, Parts};
use jolt_ui::field_extensions::Extension;
use jolt_ui::filter_component::FilterComponent;
use jolt_ui::form::{self, BorderedField, FIELD_INSETS, Outline};
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::int_text_field::IntTextField;
use jolt_ui::list_popup::{ListEntry, ListItem, ListStyle};
use jolt_ui::path_field::PathField;
use jolt_ui::search_field::{self, SearchFieldWithExtension};
use jolt_ui::search_history::SearchHistory;
use jolt_ui::search_text_area::{self, FieldBorder, Frame, Rows, SearchTextArea, Style};
use jolt_ui::spinner::{LAST_PORT, Spinner};
use jolt_ui::text_area::TextArea;
use jolt_ui::text_field::{LineWrap, TextField};
use jolt_ui::value_field::{Integer, Integers, ValueField};
use jolt_ui::{ActionButton, ActiveTheme as _, FontMetrics};

use super::{kept, open_list, set, text_field};
use crate::gallery::Content;
use crate::specimen::{Specimen, control, draggable, focusable, hovered, opens, rested, section, still};

const WIDTH: f32 = 200.;

pub fn text_fields(_: &mut Window, cx: &mut App) -> Content {
    let texts = ["Regular", "Read only", "Disabled", "main", "feature/old"].map(|text| text_field(text, cx));
    let empty = cx.new(|cx| {
        let mut field = TextField::new(cx);
        field.set_empty_text("Name");
        field
    });
    texts[1].update(cx, |field, _| field.set_read_only(true));
    texts[2].update(cx, |field, cx| field.set_enabled(false, cx));
    let selected = text_field("Some of it", cx);
    selected.update(cx, |field, cx| field.select_range(2, 7, cx));
    let extended = text_field("/usr/local/bin/git", cx);
    let numbers = ["15", "900", "4", "900"].map(|text| text_field(text, cx));
    numbers[2].update(cx, |field, cx| field.set_enabled(false, cx));
    let spinners = ["4", "0.5", "4", "8080"].map(|text| text_field(text, cx));
    let values = ["15", "61", "fifteen", "", "80, 120", "80, 12O", "80, 1200"].map(|text| text_field(text, cx));
    values[3].update(cx, |field, _| field.set_empty_text("Default: 20"));
    let arguments = text_field("--release --in \"a folder\"", cx);
    let code = "fn main() {\n    println!(\"A line that is wider than the area\");\n}\n\n// One\n// Two\n// Three";
    let areas = ["", code].map(|text| {
        let area = TextArea::field(cx);
        area.update(cx, |field, cx| {
            field.set_empty_text("Comment");
            field.set_text(text, cx);
        });
        area
    });
    let form_areas = form_areas(cx);
    let passwords = passwords(cx);
    let expandable = expandable_texts(cx);
    Content::new(move |window, cx| {
        let [regular, read_only, disabled, warning, error] = texts.clone();
        let field = |field: Entity<TextField>| BorderedField::new(field, WIDTH);
        let [minutes, wrong, stopped, told] = numbers.clone();
        let number = |field: Entity<TextField>| IntTextField::new(field, 80.).range(1..=60);
        let [whole, decimal, off, port] = spinners.clone();
        let [right, large, word, none, all, other, far] = values.clone();
        let value = |field: Entity<TextField>| ValueField::new(field, 100., Integer { default: 20, ..Integer::new(1..=60) });
        let several = |field: Entity<TextField>| ValueField::new(field, 100., Integers::new(0..=1000));
        let spinner = |spinner: Spinner| div().w(px(Spinner::width(100, window, cx))).h(px(form::field_height(cx))).child(spinner);
        vec![
            section(
                "Text fields",
                vec![
                    focusable("Regular", field(regular)),
                    focusable("Empty, with a placeholder", field(empty.clone())),
                    focusable("Selected", field(selected.clone())),
                    focusable("Read only", field(read_only).editable(false)),
                    focusable("Disabled", field(disabled).enabled(false)),
                    focusable("Warning", field(warning).outline(Some(Outline::Warning))),
                    focusable("Error", field(error).outline(Some(Outline::Error))),
                    focusable("Browse button", BrowseField::new(extended.clone(), WIDTH, Browse::File)),
                ],
            ),
            section("Password fields", passwords.iter().map(|(name, field, outline)| password_field(name, field, *outline)).collect()),
            section("Expandable fields", expandable_fields(&expandable, cx)),
            section("Text areas", form_areas.iter().map(FormArea::specimen).collect()),
            section(
                "Text areas in the editor's font",
                ["Empty, with a placeholder", "Scrolled"]
                    .into_iter()
                    .zip(areas.clone())
                    .map(|(name, area)| {
                        let area = TextArea::new(area).margin(2.);
                        focusable(name, div().w(px(WIDTH)).h(px(TextArea::height(5, 2., cx))).child(area))
                    })
                    .collect(),
            ),
            section(
                "Whole numbers",
                vec![
                    focusable("From 1 to 60", number(minutes)),
                    focusable("Out of range", number(wrong)),
                    focusable("Disabled", number(stopped).enabled(false)),
                    rested("Out of range, with the message", number(told)),
                ],
            ),
            section(
                "Spinners",
                vec![
                    focusable("Whole numbers", spinner(Spinner::new(whole, 1, 100))),
                    focusable("Fractions", spinner(Spinner::decimal(decimal, 0., 1., 0.05))),
                    focusable("Disabled", spinner(Spinner::new(off, 1, 100).enabled(false))),
                    focusable(
                        "A port",
                        div().w(px(Spinner::width(LAST_PORT, window, cx))).h(px(form::field_height(cx))).child(Spinner::port(port, 0)),
                    ),
                ],
            ),
            section(
                "Values",
                vec![
                    focusable("From 1 to 60", value(right)),
                    focusable("Out of range", value(large)),
                    focusable("Not a number", value(word)),
                    focusable("None", value(none)),
                    focusable("Several", several(all)),
                    focusable("Not all numbers", several(other)),
                    focusable("Not all in range", several(far)),
                ],
            )
            .note("The page that has such a field says what is wrong once it is applied."),
            section(
                "Arguments",
                vec![focusable("Of a program", ExpandableField::new(arguments.clone(), WIDTH, Parts::Spaces).inserts_paths(Browse::Any))],
            )
            .note("The context menu, and \u{2303}F or Ctrl+F, put a path that you choose in place of the selected text."),
        ]
    })
}

fn passwords(cx: &mut App) -> Vec<(&'static str, Entity<TextField>, Option<Outline>)> {
    let mut all = Vec::new();
    let mut add = |name: &'static str, text: &str, outline: Option<Outline>, with: fn(&mut TextField, &mut Context<TextField>)| {
        let field = cx.new(|cx| {
            let mut field = TextField::password(cx);
            field.set_text(text, cx);
            field.move_to_end(cx);
            with(&mut field, cx);
            field
        });
        all.push((name, field, outline))
    };
    add("Regular", "Some text", None, |_, _| ());
    add("Empty", "", None, |_, _| ());
    add("With a placeholder", "", None, |field, _| field.set_empty_text("Type some text"));
    add("Stored", "", None, |field, cx| field.set_password_is_stored(true, cx));
    add("Long", "A password much longer than its field is", None, |_, _| ());
    add("Selected", "Some text", None, |field, cx| field.select_range(2, 6, cx));
    add("Shown", "Some text", None, |field, cx| field.show_password(true, cx));
    add("Read only", "Some text", None, |field, _| field.set_read_only(true));
    add("Disabled", "Some text", None, |field, cx| field.set_enabled(false, cx));
    add("Error", "Some text", Some(Outline::Error), |_, _| ());
    all
}

fn password_field(name: &'static str, field: &Entity<TextField>, outline: Option<Outline>) -> Specimen {
    focusable(name, BorderedField::new(field.clone(), WIDTH).editable(name != "Read only").outline(outline))
}

fn expandable_texts(cx: &mut App) -> [Entity<TextField>; 10] {
    const OPTIONS: &str = "-Xmx2048m -Dfile.encoding=UTF-8 -ea";
    const LETTERS: &str = "alpha;beta;gamma;delta";
    let further = " and a text that goes on so far that it needs another row of the area to show all of it";
    let long: String = (0..40).map(|at| format!("-Dproperty{at}=value{};", if at == 2 { further } else { "" })).collect();
    let fields = [OPTIONS, LETTERS, OPTIONS, OPTIONS, OPTIONS, LETTERS, &long, OPTIONS, OPTIONS, OPTIONS].map(|text| text_field(text, cx));
    fields[2].update(cx, |field, cx| field.set_enabled(false, cx));
    // The area has its caret where the field has it.
    for (index, caret) in [(4, 5), (5, 5), (6, 0), (7, 5), (8, 5), (9, 5)] {
        fields[index].update(cx, |field, cx| field.select_range(caret, caret, cx));
    }
    fields
}

fn expandable_fields(fields: &[Entity<TextField>; 10], cx: &App) -> Vec<Specimen> {
    const FOOTER: &str = "Each line is an option of its own. Options that have spaces in them need quotes, and what follows a # is \
                          left out when the program starts, in this field and in the file";
    let field = |index: usize, parts: Parts| ExpandableField::new(fields[index].clone(), if index == 5 { 700. } else { WIDTH }, parts);
    let font = jolt_ui::fonts::ui_font(&cx.theme().ui_font_family);
    let end = |specimen: Specimen| specimen.mouse_at(WIDTH - 20., 17.);
    vec![
        end(focusable("By spaces", field(0, Parts::Spaces))),
        end(focusable("By semicolons", field(1, Parts::Semicolons))),
        focusable("Disabled", field(2, Parts::Spaces)),
        end(focusable("Another font", field(3, Parts::Spaces).font(font))),
        end(opens("Expanded", field(4, Parts::Spaces))),
        opens("Wide", field(5, Parts::Semicolons)).mouse_at(680., 17.),
        end(opens("Expanded, long", field(6, Parts::Semicolons))),
        end(opens("With a title", field(7, Parts::Spaces).title("VM Options"))),
        end(opens("With a title and a footer", field(8, Parts::Spaces).title("VM Options").footer("One option in each line"))),
        end(opens("With a long footer", field(9, Parts::Spaces).footer(FOOTER))),
    ]
}

/// What is typed into a find bar's field, its options (match case, words, regex), and where it is.
type Find = (Entity<TextField>, [(Rc<Cell<bool>>, FocusHandle); 3], Rc<Cell<Bounds<Pixels>>>);

/// The find bar's field, whose buttons do what they do there.
fn find_field(id: &'static str, (field, options, place): &Find, window: &Window, cx: &mut App) -> impl IntoElement + use<> {
    const WIDTH: f32 = 360.;
    const OPTIONS: [(&str, &str); 3] = [
        ("expui/inline/matchCase.svg", "find.case.sensitive"),
        ("expui/inline/exactWords.svg", "find.whole.words"),
        ("expui/inline/regex.svg", "find.regex"),
    ];
    /// `AbstractPopup.defaultPointUnderneathOf`.
    const LIST_LEFT: f32 = 2.;
    let theme = cx.theme();
    let frame = Frame { top: 3., left: 3., bottom: 3., right: 3. };
    let style = Style { islands: theme.is_islands(), border: FieldBorder::Component, reserve_clear: true, new_line: true };
    let list_background = theme.color_or("List.background", 0x191A1C);

    let shown = field.read(cx);
    let has_text = !shown.text().is_empty();
    let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
    let width = |line: &str| f32::from(jolt_ui::text_metrics::java_string_width(line, &font, theme.ui_font_size, window));
    let widest = shown.text().split('\n').map(width).fold(0., f32::max);
    let line = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx).height as f32;
    let viewport = SearchTextArea::viewport_width(frame, style, WIDTH, has_text, OPTIONS.len());
    let rows = Rows::new(shown, style, line, widest, viewport, cx);

    let button =
        |name: &str, icon: &'static str| SearchTextArea::button(ActionButton::new(SharedString::from(format!("{id}-{name}")), icon));
    let (found, under) = (field.clone(), place.clone());
    let history = button("history", "expui/inline/searchHistory.svg").help(search_text_area::history_tooltip(true, cx)).on_click(
        move |_, window, cx| {
            let found = found.clone();
            let entries = ["let mut", "fn main", "TODO"].map(|text| ListEntry::Item(ListItem::new(text, text))).into();
            let style = ListStyle { background: Some(list_background), ..Default::default() };
            let at = under.get().bottom_left() + point(px(LIST_LEFT), px(0.));
            let choose = move |text: SharedString, cx: &mut App| {
                found.update(cx, |field, cx| {
                    field.set_text(&text, cx);
                    field.move_to_end(cx);
                });
            };
            open_list(None, entries, at, style, window, choose, cx);
        },
    );
    let broken = field.clone();
    let new_line =
        button("new-line", "expui/inline/newLine.svg").help(search_text_area::new_line_tooltip(cx)).on_click(move |_, window, cx| {
            broken.update(cx, |field, cx| field.insert_break(cx));
            TextField::focus(&broken, window, cx);
        });
    let clear = has_text.then(|| SearchTextArea::clear_button(SharedString::from(format!("{id}-clear")), field.clone()));
    let mut area = SearchTextArea::new(id, field.clone(), frame, style, history, new_line).rows(rows).place(place.clone()).clear(clear);
    for ((icon, key), (option, focus)) in OPTIONS.into_iter().zip(options) {
        let (on, option) = (option.get(), option.clone());
        area = area.extra(
            SearchTextArea::option_button(SharedString::from(format!("{id}-{key}")), icon, key, on, focus, cx)
                .on_click(move |_, window, _| set(&option, !on, window)),
        );
    }
    div().w(px(WIDTH)).h(px(SearchTextArea::height_with_rows(frame, style, rows))).child(area)
}

/// A search field (`SearchTextField`) as wide as it asks to be, whose list a capture run shows of those that say so.
fn history_field(
    name: &'static str,
    (field, history): &(Entity<TextField>, Entity<SearchHistory>),
    window: &Window,
    cx: &mut App,
) -> Specimen {
    let width = 2. * FIELD_INSETS + search_field::field_preferred_width(window, cx);
    let clear = field.clone();
    let clear = Extension::clear(!field.read(cx).text().is_empty(), move |_, cx| clear.update(cx, |field, cx| field.set_text("", cx)));
    let element = BorderedField::new(field.clone(), width).history(history, cx).with_extension(clear);
    let specimen = if name.starts_with("Opened") { opens(name, element) } else { focusable(name, element) };
    specimen.mouse_at(16., 17.)
}

pub fn search_fields(_: &mut Window, cx: &mut App) -> Content {
    let mut search_field = |text: &str| {
        let field = text_field(text, cx);
        field.update(cx, |field, _| field.clear_on_escape());
        field
    };
    let (empty, filled, filter) = (search_field(""), search_field("fix"), search_field(""));
    let finds = ["", "let mut", "let mut", "let mut"].map(|text| {
        let field = text_field(text, cx);
        field.update(cx, |field, cx| field.set_multiline(cx));
        let options = [false, true, false].map(|on| (kept(on), cx.focus_handle().tab_stop(true)));
        (field, options, Rc::new(Cell::new(Bounds::default())))
    });
    let (case, words) = (kept(false), kept(true));
    // `SearchTextField.setHistory`.
    let mut with_history = |text: &str, texts: &[&str]| {
        let field = text_field(text, cx);
        let history = SearchHistory::new(&field, texts.iter().map(|text| (*text).to_owned()).collect(), cx);
        (field, history)
    };
    const FEW: [&str; 3] = ["color scheme", "font", "keymap"];
    const LONG: &str = "a search that goes on for much longer than the field it was typed into is wide";
    let histories = [
        ("Empty", with_history("", &FEW)),
        ("With text", with_history("font", &FEW)),
        ("Opened", with_history("", &FEW)),
        ("Opened, with a long text", with_history("", &[LONG, "font", "tabs", "indent", "wrap"])),
    ];
    let user = Rc::new(RefCell::new(Some(SharedString::from("me"))));
    let (branch, paths) = (Rc::new(RefCell::new(None)), Rc::new(RefCell::new(None)));
    Content::new(move |window, cx| {
        let boxed = |field: SearchFieldWithExtension| div().w(px(260.)).h(px(search_field::height(cx))).child(field);
        let toggle = |icon: &'static str, name: &'static str, value: &std::rc::Rc<std::cell::Cell<bool>>| {
            let (shown, value) = (value.get(), value.clone());
            Extension::toggle(icon, shown, HelpTooltip::new(name), move |window, _| set(&value, !value.get(), window))
        };
        let clear = filled.clone();
        let options =
            vec![toggle("expui/inline/matchCase.svg", "Match Case", &case), toggle("expui/inline/exactWords.svg", "Words", &words)];
        let with_list = |id: &'static str, name: &'static str, value: &Rc<RefCell<Option<SharedString>>>, choices: [&'static str; 3]| {
            let (chosen, reset) = (value.clone(), value.clone());
            FilterComponent::new(id, name)
                .value(value.borrow().clone())
                .tooltip(value.borrow().clone())
                .on_show_popup(move |bounds, window, cx| {
                    let chosen = chosen.clone();
                    let choose = move |choice, cx: &mut App| {
                        *chosen.borrow_mut() = Some(choice);
                        cx.refresh_windows();
                    };
                    let entries = choices.map(|text| ListEntry::Item(ListItem::new(text, text))).into();
                    open_list(None, entries, bounds.bottom_left(), Default::default(), window, choose, cx);
                })
                .on_reset(move |window, _| {
                    *reset.borrow_mut() = None;
                    window.refresh();
                })
        };
        vec![
            section(
                "Search fields",
                vec![
                    focusable("Empty", boxed(SearchFieldWithExtension::new("Search").editor(empty.clone()))),
                    focusable(
                        "With text",
                        boxed(SearchFieldWithExtension::new("Search").editor(filled.clone()).on_clear(move |_, cx| {
                            clear.update(cx, |field, cx| field.set_text("", cx));
                        })),
                    ),
                    focusable("Options", boxed(SearchFieldWithExtension::new("Text or hash").editor(filter.clone()).extensions(options))),
                ],
            ),
            section("With a history", histories.iter().map(|(name, field)| history_field(name, field, window, cx)).collect())
                .note("What was searched for before is behind the icon."),
            section(
                "Find bar",
                vec![
                    focusable("Empty", find_field("find", &finds[0], window, cx)),
                    focusable("With text", find_field("find-text", &finds[1], window, cx)),
                    focusable("An option", find_field("find-option", &finds[2], window, cx)).focused_by(finds[2].1[0].1.clone()),
                    focusable("A selected option", find_field("find-selected", &finds[3], window, cx)).focused_by(finds[3].1[1].1.clone()),
                ],
            )
            .note("Earlier searches, a new line, match case, whole words, and regular expression."),
            section(
                "Filters",
                vec![
                    control("Set", with_list("user", "User", &user, ["me", "Ada", "Grace"])),
                    control("Not set", with_list("branch", "Branch", &branch, ["HEAD", "master", "gallery"])),
                    control("Disabled", FilterComponent::new("date", "Date").enabled(false)),
                    control("As a field of a form", with_list("paths", "Paths", &paths, ["src/", "docs/", "README.md"]).as_field("All")),
                ],
            ),
        ]
    })
}

pub fn path_field(_: &mut Window, cx: &mut App) -> Content {
    let history = vec!["/usr/local".into(), "/tmp".into()];
    let field = cx.new(|cx| PathField::new(history, "/usr/local", 40, "Open", false, cx));
    Content::new(move |window, cx| {
        let (width, height) = (field.read(cx).preferred_width(window, cx), PathField::height(cx));
        field.update(cx, |field, _| field.lay_out(width));
        vec![section("Path fields", vec![focusable("With a history", div().w(px(width)).h(px(height)).child(field.clone()))])]
    })
}

/// 26 December 2026, noon, in UTC.
const DATE: i64 = 1_798_286_400_000;

pub fn dates(window: &mut Window, cx: &mut App) -> Content {
    let regular = cx.new(|cx| DatePicker::new(DATE, window, cx));
    let disabled = cx.new(|cx| {
        let mut picker = DatePicker::new(DATE, window, cx);
        picker.set_enabled(false, cx);
        picker
    });
    let mut calendar = || cx.new(|cx| CalendarPane::new(chrono::NaiveDate::from_ymd_opt(2026, 12, 26), cx));
    let (month, arrows) = (calendar(), calendar());
    Content::new(move |window, cx| {
        let (text, button) = DatePicker::preferred_width(DATE, window, cx);
        let field = |picker: &Entity<DatePicker>| div().w(px(text + button)).h(px(form::field_height(cx))).child(picker.clone());
        let (width, height) = CalendarPane::preferred_size(2026, window, cx);
        let calendar = |pane: &Entity<CalendarPane>| div().w(px(width)).h(px(height)).child(pane.clone());
        vec![
            section("Date pickers", vec![focusable("Regular", field(&regular)), focusable("Disabled", field(&disabled))]),
            section(
                "Calendar",
                vec![focusable("A month", calendar(&month)).focused_by(month.focus_handle(cx)), focusable("Its arrows", calendar(&arrows))],
            ),
        ]
    })
}

pub fn colors(window: &mut Window, cx: &mut App) -> Content {
    let mut panel = |color: Option<Color>, change: &dyn Fn(&mut ColorPanel, &mut gpui::Context<ColorPanel>)| {
        cx.new(|cx| {
            let mut panel = ColorPanel::new(cx);
            panel.set_color(color, cx);
            change(&mut panel, cx);
            panel
        })
    };
    let color = Color::from_rgb(0x3574F0);
    let regular = panel(Some(color), &|_, _| {});
    let light = panel(Some(Color::from_rgb(0xFFD21F)), &|_, _| {});
    let opacity = panel(Some(Color::rgba(0x35, 0x74, 0xF0, 0x80)), &|panel, cx| panel.set_with_opacity(true, cx));
    let none = panel(None, &|_, _| {});
    let disabled = panel(Some(color), &|panel, cx| panel.set_enabled(false, cx));
    let pickers = [panel(Some(color), &|_, _| {}), panel(Some(color), &|panel, cx| panel.set_with_opacity(true, cx))];
    let named = ["Green", "Custom", "None"].map(|name| {
        cx.new(|cx| {
            let mut colors = ColorSelection::new(NamedColor::of_files(cx), cx);
            match name {
                "Custom" => colors.select_custom(color, cx),
                name => colors.select(name, cx),
            }
            colors
        })
    });
    let checks =
        [("Off", false), ("On", true)].map(|(name, on)| (name, cx.new(|cx| CheckBoxWithColor::new("Caret color", on, Some(color), cx))));
    let mut chooser = |color, with_opacity, settings: ColorPickerSettings| {
        let before = cx.default_global::<ColorPickerSettings>().clone();
        cx.set_global(settings);
        let chooser = cx.new(|cx| ColorChooser::new(Some(color), with_opacity, false, window, cx));
        cx.set_global(before);
        chooser
    };
    let recent = vec![
        Color::rgb(255, 0, 0),
        color,
        Color { a: 128, ..color },
        Color::BLACK,
        Color::WHITE,
        Color::rgb(95, 184, 101),
        Color::rgb(1, 2, 3),
        Color::rgb(4, 5, 6),
        Color::rgb(7, 8, 9),
        Color::rgb(250, 200, 150),
        Color::rgb(20, 40, 60),
        Color::rgb(200, 100, 50),
    ];
    let kept = ColorPickerSettings::default;
    let choosers = [
        chooser(color, false, kept()),
        chooser(Color { a: 128, ..color }, true, kept()),
        chooser(color, false, ColorPickerSettings { recent: recent.clone(), ..kept() }),
        chooser(color, false, ColorPickerSettings { chooser_hsb: true, ..kept() }),
    ];
    let [chosen, with_opacity, after_others, in_hsb] = choosers;
    let hints = [(); 2].map(|()| chooser(Color { a: 128, ..color }, true, kept()));
    let over_pipette = chooser(color, false, kept());
    let of_recent = chooser(color, false, ColorPickerSettings { recent, ..kept() });
    Content::new(move |_, _| {
        let dialog = |name: &'static str, copies: bool| {
            opens(
                name,
                Button::new(name, "Choose a Color").on_click(move |_, window, cx| {
                    let options = ColorChooserOptions { copies, ..ColorChooserOptions::new("Choose color", Some(color)) };
                    options.show(window, |_, _| {}, |_, _| {}, cx);
                }),
            )
        };
        vec![
            section(
                "Color fields",
                vec![
                    focusable("Regular", regular.clone()),
                    focusable("Light", light.clone()),
                    focusable("With opacity", opacity.clone()),
                    focusable("None", none.clone()),
                    focusable("Disabled", disabled.clone()),
                ],
            ),
            section("Picker", vec![opens("Color", pickers[0].clone()), opens("Color and opacity", pickers[1].clone())])
                .note("A field opens it when pressed."),
            section(
                "Named colors",
                ["Green", "Custom", "None"]
                    .into_iter()
                    .zip(named.clone())
                    .map(|(name, colors)| focusable(name, colors).mouse_at(10., 10.))
                    .collect(),
            )
            .note("The names show when chosen or under the mouse. The arrow keys choose too, and the last one opens the picker."),
            section("Check boxes with a color", checks.iter().map(|(name, check)| focusable(*name, check.clone())).collect())
                .note("A click on the color of a checked one opens the dialog."),
            section("Color dialog", vec![dialog("To choose", false), dialog("To copy", true)])
                .note("A color field in a dialog without room for the picker opens it too."),
            section(
                "Color chooser",
                vec![
                    // From one place on the wheel to another.
                    draggable("A color", chosen.clone()).mouse_at(55., 336.).then_mouse_at(205., 186.),
                    still("With opacity", with_opacity.clone()),
                    still("With recent colors", after_others.clone()),
                    still("Hue, saturation and brightness", in_hsb.clone()),
                    hovered("The pipette", over_pipette.clone()).mouse_at(13., 21.),
                ],
            )
            .note("What the dialog holds. Its sliders answer the wheel too. The pipette takes a color from anywhere on the screen."),
            section(
                "Hints of the color chooser",
                vec![
                    rested("Brightness", hints[0].clone()).mouse_at(387., 187.),
                    rested("Opacity", hints[1].clone()).mouse_at(205., 397.),
                    rested("Recent color", of_recent.clone()).mouse_at(65., 411.),
                ],
            ),
        ]
    })
}

/// A text area as in a form.
struct FormArea {
    name: &'static str,
    field: Entity<TextField>,
    height: f32,
    outline: Option<Outline>,
    pane: bool,
}

impl FormArea {
    fn specimen(&self) -> Specimen {
        let area = TextArea::in_form(self.field.clone()).outline(self.outline);
        if self.pane {
            focusable(self.name, div().w(px(AREA_WIDTH)).h(px(self.height)).child(area))
        } else {
            focusable(self.name, div().w(px(63.)).h(px(34.)).child(TextArea::new(self.field.clone()).without_pane()))
        }
    }
}

const AREA_WIDTH: f32 = 254.;

fn form_areas(cx: &mut App) -> Vec<FormArea> {
    const LONG: &str = "A sentence that is longer than the area is wide goes on in the next line.\nShort\n\n\
        AWordThatIsLongerThanTheWholeAreaIsWideHasNowhereToBreakSoItIsCut and more";
    const WIDE: &str = "First line\nA line that is much wider than the area, which doesn't wrap it, so it scrolls\n\nLast line";
    let mut areas = Vec::new();
    let mut add = |name, text: &str, height, cx: &mut App, change: &dyn Fn(&mut TextField, &mut gpui::Context<TextField>)| {
        let field = TextArea::form_field(cx);
        field.update(cx, |field, cx| {
            field.set_empty_text("Type some text here");
            field.set_text(text, cx);
            field.select_range(0, 0, cx);
            change(field, cx);
        });
        areas.push(FormArea { name, field, height, outline: None, pane: true });
    };
    add("Regular", "First line\nSecond line", 100., cx, &|_, _| {});
    add("Empty", "", 100., cx, &|_, _| {});
    add("Disabled", "First line\nSecond line", 100., cx, &|field, cx| field.set_enabled(false, cx));
    add("Error", "First line", 100., cx, &|_, _| {});
    add("Warning", "First line", 100., cx, &|_, _| {});
    add("Wrapped at words", LONG, 200., cx, &|field, cx| field.set_line_wrap(LineWrap::Words, cx));
    add("Wrapped anywhere", LONG, 200., cx, &|field, cx| field.set_line_wrap(LineWrap::Anywhere, cx));
    add("Wrapped and scrolled", &format!("{LONG}\n{LONG}"), 100., cx, &|field, cx| field.set_line_wrap(LineWrap::Words, cx));
    add("Wrapped and selected", LONG, 200., cx, &|field, cx| {
        field.set_line_wrap(LineWrap::Words, cx);
        field.select_range(10, 100, cx);
    });
    add("Selected lines", WIDE, 100., cx, &|field, cx| field.select_range(3, 95, cx));
    add("Scrolled sideways", WIDE, 100., cx, &|field, cx| field.select_range(50, 50, cx));
    add("Tabs", "a\tb\n\tc\nlonger text\td\n12345678901234\te", 100., cx, &|_, _| {});
    add("Without a pane", "Some text\nNew line", 34., cx, &|_, _| {});
    for area in &mut areas {
        area.outline = match area.name {
            "Error" => Some(Outline::Error),
            "Warning" => Some(Outline::Warning),
            _ => None,
        };
        area.pane = area.name != "Without a pane";
    }
    areas
}
