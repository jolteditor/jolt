//! What is typed into.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{App, AppContext as _, Entity, ParentElement as _, SharedString, Styled as _, Window, div, px};
use jolt_theme::Color;
use jolt_ui::browse_field::{Browse, BrowseField};
use jolt_ui::calendar_pane::CalendarPane;
use jolt_ui::color_panel::ColorPanel;
use jolt_ui::date_picker::DatePicker;
use jolt_ui::field_extensions::Extension;
use jolt_ui::filter_component::FilterComponent;
use jolt_ui::form::{self, BorderedField, Outline};
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::int_text_field::IntTextField;
use jolt_ui::list_popup::{ListEntry, ListItem};
use jolt_ui::path_field::PathField;
use jolt_ui::search_field::{self, SearchFieldWithExtension};
use jolt_ui::search_text_area::{FieldBorder, Frame, SearchTextArea, Style};
use jolt_ui::spinner::Spinner;
use jolt_ui::text_field::TextField;
use jolt_ui::{ActionButton, ActiveTheme as _};

use super::{kept, open_list, set, text_field};
use crate::gallery::Content;
use crate::specimen::{control, focusable, opens, rested, section, still};

const WIDTH: f32 = 200.;

pub fn text_fields(_: &mut Window, cx: &mut App) -> Content {
    let texts = ["Regular", "Read only", "Disabled", "main", "feature/old"].map(|text| text_field(text, cx));
    let empty = cx.new(|cx| {
        let mut field = TextField::new(cx);
        field.set_placeholder("Name");
        field
    });
    texts[1].update(cx, |field, _| field.set_read_only(true));
    texts[2].update(cx, |field, cx| field.set_enabled(false, cx));
    let extended = text_field("/usr/local/bin/git", cx);
    let numbers = ["15", "900", "4", "900"].map(|text| text_field(text, cx));
    numbers[2].update(cx, |field, cx| field.set_enabled(false, cx));
    let spinners = ["4", "0.5", "4"].map(|text| text_field(text, cx));
    Content::new(move |window, cx| {
        let [regular, read_only, disabled, warning, error] = texts.clone();
        let field = |field: Entity<TextField>| BorderedField::new(field, WIDTH);
        let [minutes, wrong, stopped, told] = numbers.clone();
        let number = |field: Entity<TextField>| IntTextField::new(field, 80.).range(1..=60);
        let [whole, decimal, off] = spinners.clone();
        let spinner = |spinner: Spinner| div().w(px(Spinner::width(100, window, cx))).h(px(form::field_height(cx))).child(spinner);
        vec![
            section(
                "Text fields",
                vec![
                    focusable("Regular", field(regular)),
                    focusable("Empty, with a placeholder", field(empty.clone())),
                    focusable("Read only", field(read_only).editable(false)),
                    focusable("Disabled", field(disabled).enabled(false)),
                    focusable("Warning", field(warning).outline(Some(Outline::Warning))),
                    focusable("Error", field(error).outline(Some(Outline::Error))),
                    focusable("Browse button", BrowseField::new(extended.clone(), WIDTH, Browse::File)),
                ],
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
                ],
            ),
            section("Context help", vec![still("Icon", form::context_help())]),
        ]
    })
}

pub fn search_fields(_: &mut Window, cx: &mut App) -> Content {
    let (empty, filled, filter) = (text_field("", cx), text_field("fix", cx), text_field("", cx));
    let (find, find_more) = (text_field("", cx), text_field("let mut", cx));
    let (case, words) = (kept(false), kept(true));
    let user = Rc::new(RefCell::new(Some(SharedString::from("me"))));
    let branch = Rc::new(RefCell::new(None));
    Content::new(move |_, cx| {
        let boxed = |field: SearchFieldWithExtension| div().w(px(260.)).h(px(search_field::height(cx))).child(field);
        let toggle = |icon: &'static str, name: &'static str, value: &std::rc::Rc<std::cell::Cell<bool>>| {
            let (shown, value) = (value.get(), value.clone());
            Extension::toggle(icon, shown, HelpTooltip::new(name), move |window, _| set(&value, !value.get(), window))
        };
        let clear = filled.clone();
        let options =
            vec![toggle("expui/inline/matchCase.svg", "Match Case", &case), toggle("expui/inline/exactWords.svg", "Words", &words)];
        let area = |id: &'static str, field: &Entity<TextField>| {
            let frame = Frame { top: 3., left: 3., bottom: 3., right: 3. };
            let style = Style { islands: cx.theme().is_islands(), border: FieldBorder::Component, reserve_clear: true };
            let button = |id: &'static str, icon: &'static str| SearchTextArea::button(ActionButton::new(id, icon));
            let has_text = !field.read(cx).text().is_empty();
            let area = SearchTextArea::new(
                id,
                field.clone(),
                frame,
                style,
                button("history", "expui/inline/searchHistory.svg"),
                button("new-line", "expui/inline/newLine.svg"),
            )
            .clear(has_text.then(|| SearchTextArea::clear_button("clear", field.clone())))
            .extra(button("case", "expui/inline/matchCase.svg"))
            .extra(button("words", "expui/inline/exactWords.svg"))
            .extra(button("regex", "expui/inline/regex.svg"));
            div().w(px(360.)).h(px(SearchTextArea::height(frame, style))).child(area)
        };
        let with_list = |id: &'static str, name: &'static str, value: &Rc<RefCell<Option<SharedString>>>, choices: [&'static str; 3]| {
            let (chosen, reset) = (value.clone(), value.clone());
            FilterComponent::new(id, name)
                .value(value.borrow().clone())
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
            section("Find bar", vec![focusable("Empty", area("find", &find)), focusable("With text", area("find-text", &find_more))]),
            section(
                "Filters",
                vec![
                    control("Set", with_list("user", "User", &user, ["me", "Ada", "Grace"])),
                    control("Not set", with_list("branch", "Branch", &branch, ["HEAD", "master", "gallery"])),
                    control("Disabled", FilterComponent::new("date", "Date").enabled(false)),
                ],
            ),
        ]
    })
}

pub fn path_field(_: &mut Window, cx: &mut App) -> Content {
    let history = vec!["/usr/local".into(), "/tmp".into()];
    let field = cx.new(|cx| PathField::new(history, "/usr/local", 40, "Open", |path| path.is_dir(), cx));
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
    let calendar = cx.new(|cx| CalendarPane::new(chrono::NaiveDate::from_ymd_opt(2026, 12, 26), cx));
    Content::new(move |window, cx| {
        let (text, button) = DatePicker::preferred_width(DATE, window, cx);
        let field = |picker: &Entity<DatePicker>| div().w(px(text + button)).h(px(form::field_height(cx))).child(picker.clone());
        let (width, height) = CalendarPane::preferred_size(2026, window, cx);
        vec![
            section("Date pickers", vec![focusable("Regular", field(&regular)), focusable("Disabled", field(&disabled))]),
            section("Calendar", vec![focusable("A month", div().w(px(width)).h(px(height)).child(calendar.clone()))]),
        ]
    })
}

pub fn colors(_: &mut Window, cx: &mut App) -> Content {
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
    Content::new(move |_, _| {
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
        ]
    })
}
