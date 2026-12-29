//! What is pressed.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Bounds, ClickEvent, Context, Div, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Point, Render, SharedString, Styled as _, Subscription, Window, canvas, div, px,
};
use jolt_ui::action_button_with_text::TextAlignment;
use jolt_ui::action_toolbar::{ActionToolbar, ToolbarLayout};
use jolt_ui::browser_link::BrowserLink;
use jolt_ui::button::{Button, HelpButton, OptionButton};
use jolt_ui::checkbox::CheckBox;
use jolt_ui::disclosure_button::DisclosureButton;
use jolt_ui::drop_down_link::DropDownLink;
use jolt_ui::floating_toolbar::{FloatingToolbar, TRANSLUCENT_BACKGROUND_ALPHA, with_floating_toolbars};
use jolt_ui::form::Outline;
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::hint_toolbar::{HintButton, HintToolbar};
use jolt_ui::hyperlink_label::HyperlinkLabel;
use jolt_ui::jb_list::{self, JbList};
use jolt_ui::keep_popup::Toggles;
use jolt_ui::link_label::LinkLabel;
use jolt_ui::linked_label::{LabelPart, LinkedLabel};
use jolt_ui::list_popup::{ItemFont, ListEntry, ListItem, ListPopup, ListStyle};
use jolt_ui::mnemonic::without_marker;
use jolt_ui::on_off_button::OnOffButton;
use jolt_ui::pill_button::PillButton;
use jolt_ui::popup_menu::{ContextMenu, MenuEntry, MenuIcon, MenuItem};
use jolt_ui::segmented_button::{Segment, SegmentedButton, SegmentedChoice};
use jolt_ui::toolbar_combo::ToolbarCombo;
use jolt_ui::toolbar_decorator::{DecoratorButton, ToolbarDecorator};
use jolt_ui::{ActionButton, ActionButtonWithText, ActiveTheme as _, current_theme, icon};

use super::{LETTERS, kept, open_list, say_choice, set};
use crate::gallery::{Content, say};
use crate::owner::{Owner, watch};
use crate::specimen::{Specimen, control, draggable, lettered, opened, opens, opens_at_end, rested, section, still};

const COMMIT: &[&str] = &["Commit and Push…", "Create Patch…"];
const MERGE: &[&str] = &["Merge without Fast-Forward", "Squash and Merge"];
const PUSH: &[&str] = &["Force Push"];

/// Says that the component was pressed.
fn pressed(name: impl Into<SharedString>) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let text = SharedString::from(format!("Pressed {}", name.into()));
    move |_, _, cx| say(text.clone(), cx)
}

/// Opens a list of these at the place, and says what was chosen.
fn choose_from(items: &[&'static str], at: Point<Pixels>, style: ListStyle, window: &Window, cx: &mut App) {
    let entries = items.iter().map(|text| ListEntry::Item(ListItem::new(*text, *text))).collect();
    open_list(None, entries, at, style, window, say_choice, cx);
}

fn option_button(id: &'static str, label: &'static str, options: &'static [&'static str]) -> OptionButton {
    OptionButton::new(id, label).on_click(pressed(without_marker(label))).on_arrow(move |arrow, window, cx| {
        let (origin, style) = OptionButton::list_place(label, arrow, window, cx);
        let entries = OptionButton::list_entries(options.iter().map(|text| ListItem::new(*text, *text)));
        open_list(None, entries, origin, style, window, say_choice, cx);
    })
}

/// A button that opens a list under it.
fn drop_down(id: &'static str) -> Div {
    let place = Rc::new(Cell::new(Bounds::default()));
    let record = place.clone();
    let button = ActionButton::new(id, "expui/general/add.svg").dropdown(true).on_click(move |_, window, cx| {
        choose_from(&["File", "Directory", "Scratch File"], place.get().bottom_left(), ListStyle::default(), window, cx)
    });
    div()
        .relative()
        .child(button)
        .child(canvas(move |bounds, _, _| record.set(bounds), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
}

pub fn buttons(_: &mut Window, _: &mut App) -> Content {
    Content::new(|_, cx| {
        let theme = cx.theme();
        let (background, border, text) = (gpui::rgb(0x3574F0).into(), current_theme::window::separator(theme), gpui::white());
        vec![
            section(
                "Push buttons",
                vec![
                    control("Default", Button::new("default", "OK").default_button(true).on_click(pressed("OK"))),
                    control("Regular", Button::new("regular", "Cancel").on_click(pressed("Cancel"))),
                    control(
                        "Long text",
                        Button::new("long", "Show Differences with Clipboard").on_click(pressed("Show Differences with Clipboard")),
                    ),
                    control("Default, disabled", Button::new("default-disabled", "OK").default_button(true).enabled(false)),
                    control("Disabled", Button::new("disabled", "Cancel").enabled(false)),
                ],
            ),
            section(
                "Variants",
                vec![
                    control("Small", Button::new("small", "Apply").small().on_click(pressed("Apply"))),
                    control("Browse", Button::browse("browse").on_click(pressed("Browse"))),
                    control("Icon", Button::icon("icon", "expui/general/settings.svg").on_click(pressed("Settings"))),
                    control(
                        "Colors of its own",
                        Button::new("colors", "Commit").colors(background, border, text).on_click(pressed("Commit")),
                    ),
                    control("Help", HelpButton::new("help").on_click(pressed("the help button"))),
                    control("Not working yet", Button::new("unported", "Later").unported()),
                ],
            ),
            section(
                "Letters",
                vec![
                    lettered("Regular", Button::new("letter", "\u{1B}Merge").on_click(pressed("Merge"))),
                    lettered("Default", Button::new("letter-default", "Comm\u{1B}it").default_button(true).on_click(pressed("Commit"))),
                    lettered("With options", option_button("letter-options", "\u{1B}Push", PUSH)),
                    lettered("Disabled", Button::new("letter-disabled", "\u{1B}Validate").enabled(false)),
                ],
            )
            .note(LETTERS),
            section(
                "Option buttons",
                vec![
                    control("Default", option_button("option-default", "Commit", COMMIT).default_button(true)),
                    control("Regular", option_button("option", "Merge", MERGE)),
                    control("Disabled", OptionButton::new("option-disabled", "Merge").enabled(false)),
                    opens_at_end("Its options", option_button("option-open", "Merge", MERGE)),
                ],
            ),
            section("Disclosure buttons", disclosure_buttons(cx)),
        ]
    })
}

fn disclosure_buttons(cx: &App) -> Vec<Specimen> {
    const ADD: &str = "expui/general/add.svg";
    let said = |text: &'static str| move |_: &Bounds<Pixels>, _: &mut Window, cx: &mut App| say(format!("Pressed {text}"), cx);
    let plain = |id: &'static str, text: &'static str| DisclosureButton::new(id, text).on_click(said(text));
    let button = |id: &'static str, text: &'static str| plain(id, text).icon(ADD);
    let acting = |id: &'static str| button(id, "Remote").width(278.).on_action(said("the action"));
    let blue = cx.theme().color_or("Button.default.startBackground", 0x3871E1);
    vec![
        control("Regular", button("disclosure", "New project").width(278.)),
        control("As wide as its text", button("disclosure-narrow", "New project")),
        control("Text only", plain("disclosure-text", "New project")),
        control("Short text", plain("disclosure-short", "Go")),
        control("Icon after the text", button("disclosure-right", "Plugins").right_icon("expui/status/info.svg").width(278.)),
        control("Without an arrow", button("disclosure-no-arrow", "Open").without_arrow()),
        control("With an action", acting("disclosure-action")),
        control("With an action, under the mouse", acting("disclosure-action-hovered")).mouse_at(253., 20.),
        control("Small", DisclosureButton::small("disclosure-small", "New project").icon(ADD).on_click(said("New project"))),
        control("Cut text", button("disclosure-cut", "A text that is longer than its button").width(160.)),
        control("Own background", button("disclosure-blue", "New project").background(blue)),
    ]
}

const RUN: &str = "expui/run/run.svg";
const SETTINGS: &str = "expui/general/settings.svg";

/// A button with a text in a toolbar, with the mouse over it for its other states.
fn with_text(name: &'static str, button: ActionButtonWithText, window: &Window, cx: &App) -> Specimen {
    let beside = |name: &'static str, icon: &'static str| ActionButton::new(name, icon).on_click(pressed(name));
    let toolbar = ActionToolbar::new(name).button(beside("Before", "expui/general/add.svg")).text_button(button, window, cx);
    let toolbar = toolbar.button(beside("After", "expui/general/remove.svg"));
    control(name, div().w(px(220.)).child(toolbar)).mouse_at(45., 17.)
}

/// A toolbar with a split button, whose menu changes what its icon does.
struct SplitButtons {
    menu: ContextMenu,
    chosen: usize,
}

/// What a split button can do: its name and icon.
const RUNS: [(&str, &str); 2] = [("Run", RUN), ("Debug", "expui/run/debug.svg")];

impl SplitButtons {
    fn toolbar(id: &'static str, button: ActionButton) -> Div {
        let beside = |name: &'static str, icon: &'static str| ActionButton::new(name, icon).on_click(pressed(name));
        let toolbar = ActionToolbar::new(id).button(beside("Before", "expui/general/add.svg")).button(button);
        div().w(px(160.)).child(toolbar.button(beside("After", "expui/general/remove.svg")))
    }

    fn open(host: &Entity<Self>, bounds: &Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let entries = RUNS.map(|(name, icon)| MenuEntry::Item(MenuItem { icon: MenuIcon::Path(icon.into()), ..MenuItem::new(name, name) }));
        host.update(cx, |host, cx| {
            let choose = |host: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| {
                host.chosen = RUNS.iter().position(|(name, _)| id == *name).unwrap_or_default();
                say(format!("Pressed {id}"), cx);
            };
            ContextMenu::show(host, |host| &mut host.menu, entries.into(), bounds.bottom_left(), choose, window, cx);
        });
    }
}

impl Render for SplitButtons {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().children(self.menu.render(window))
    }
}

pub fn action_buttons(_: &mut Window, cx: &mut App) -> Content {
    let toggled = kept(true);
    let split_host = cx.new(|_| SplitButtons { menu: Default::default(), chosen: 0 });
    let host = split_host.clone();
    Content::new(move |window, cx| {
        let theme = cx.theme();
        let selected = current_theme::action_button::pressed_background(theme);
        let button = |id: &'static str, icon: &'static str| ActionButton::new(id, icon).on_click(pressed(id));
        let toggle = {
            let toggled = toggled.clone();
            ActionButton::new("toggle", "expui/general/show.svg")
                .selected(toggled.get(), selected, None)
                .on_click(move |_, window, _| set(&toggled, !toggled.get(), window))
        };
        let split = |id: &'static str, icon: &'static str, name: &'static str| {
            let host = host.clone();
            let button = ActionButton::new(id, icon).on_click(pressed(name));
            button.split(move |bounds, window, cx| SplitButtons::open(&host, bounds, window, cx))
        };
        let (name, icon) = RUNS[host.read(cx).chosen];
        let run = |id: &'static str| SplitButtons::toolbar(id, split(id, icon, name).tooltip(name));
        let wrap = split("split-selected", "expui/general/softWrap.svg", "Wrap").selected(true, selected, None);
        let off = split("split-off", RUNS[0].1, "Run").disabled(true);
        let text = |id: &'static str, name: &'static str| ActionButtonWithText::new(id, name).on_click(pressed(name));
        let alone = |id: &'static str, name: &'static str| text(id, name).icon(SETTINGS).border(Default::default());
        let help = HelpTooltip::new("Refresh").shortcut(Some("⌘R".into())).description("Reads the changes from the disk again.");
        vec![
            section(
                "Icon buttons",
                vec![
                    control("Regular", button("regular", "expui/general/add.svg")),
                    control("Toggle", toggle),
                    control("With a drop-down", drop_down("dropdown")),
                    control("With a badge", button("badge", "expui/general/settings.svg").badge(Some(jolt_ui::warning_badge(theme)))),
                    control("Live", button("live", "expui/run/run.svg").live(true, cx)),
                    control("Disabled", button("disabled", "expui/general/add.svg").disabled(true)),
                ],
            ),
            section(
                "Split buttons",
                vec![
                    control("The icon", run("split-icon")).mouse_at(43., 17.),
                    control("The arrow", run("split-arrow")).mouse_at(67., 17.),
                    control("Selected", SplitButtons::toolbar("split-selected-bar", wrap)).mouse_at(43., 17.),
                    control("Disabled", SplitButtons::toolbar("split-off-bar", off)).mouse_at(43., 17.),
                ],
            )
            .note("The arrow's menu changes what the icon does."),
            section(
                "Tooltips",
                vec![
                    rested("Text", button("tooltip", "expui/general/remove.svg").tooltip("Remove")),
                    rested("Shortcut and description", button("help", "expui/general/refresh.svg").help(help)),
                ],
            ),
            section(
                "With text",
                vec![
                    with_text("A text", text("a-text", "Preview"), window, cx),
                    with_text("With an icon", text("with-icon", "Run").icon(RUN), window, cx),
                    with_text("Disabled", text("disabled", "Run").icon(RUN).disabled(true), window, cx),
                    with_text("Selected", text("selected", "Preview").icon(SETTINGS).selected(true), window, cx),
                    with_text("Small", text("small", "Run").icon(RUN).small(theme), window, cx),
                    with_text("Small, selected", text("small-selected", "Preview").small(theme).selected(true), window, cx),
                    with_text("With an arrow", text("with-arrow", "Preview").arrow(), window, cx),
                    with_text("With an icon and an arrow", text("icon-arrow", "Preview").icon(SETTINGS).arrow(), window, cx),
                    with_text("An arrow, disabled", text("arrow-off", "Preview").icon(SETTINGS).arrow().disabled(true), window, cx),
                    with_text("Small, with an arrow", text("small-arrow", "Preview").small(theme).arrow(), window, cx),
                    with_text("With a letter", text("letter", "Replace").mnemonic(0), window, cx),
                ],
            ),
            section(
                "With text and room to spare",
                vec![
                    control("Wide", alone("wide", "Preview").width(160.)),
                    control("Wide, at the left", alone("wide-left", "Preview").width(160.).alignment(TextAlignment::Left)),
                    control("Wide, at the right", alone("wide-right", "Preview").width(160.).alignment(TextAlignment::Right)),
                    control("Icon after the text", alone("icon-after", "Preview").icon_after()),
                    control("Wide, with an arrow", alone("wide-arrow", "Preview").width(160.).arrow()),
                    control(
                        "Wide, at the left, with an arrow",
                        alone("wide-left-arrow", "Preview").width(160.).alignment(TextAlignment::Left).arrow(),
                    ),
                    control(
                        "Wide, at the right, with an arrow",
                        alone("wide-right-arrow", "Preview").width(160.).alignment(TextAlignment::Right).arrow(),
                    ),
                    control("Cut", alone("cut", "Show the Preview").width(80.)),
                    control("Cut, with an arrow", alone("cut-arrow", "Show the Preview").width(80.).arrow()),
                ],
            ),
        ]
    })
    .over(split_host)
}

pub fn toolbars(_: &mut Window, cx: &mut App) -> Content {
    let list = cx.new(|cx| {
        let height = f32::from(current_theme::list::row_height(cx.theme()));
        const IGNORED: [&str; 3] = ["*.log", "target", "node_modules"];
        JbList::new(IGNORED.len(), height, |row, _, cx| jb_list::paint_text(IGNORED[row.item], row, cx), cx)
            .with_text(|item| IGNORED[item].to_owned())
            .with_first_selected(cx)
    });
    let checked = [[Some(false), Some(true), None], [None, Some(false), Some(true)]].map(kept);
    Content::new(move |window, cx| {
        let button = |id: &'static str, icon: &'static str| ActionButton::new(id, icon).tooltip(id).on_click(pressed(id));
        let five = |id: &'static str| {
            ActionToolbar::new(id)
                .button(button("Refresh", "expui/general/refresh.svg"))
                .button(button("Undo", "expui/general/undo.svg"))
                .separator()
                .button(button("Expand All", "expui/general/expandAll.svg"))
                .button(button("Collapse All", "expui/general/collapseAll.svg"))
                .button(button("Settings", "expui/general/settings.svg"))
        };
        let toolbar = |id: &'static str| {
            ActionToolbar::new(id)
                .button(button("Refresh", "expui/general/refresh.svg"))
                .button(button("Undo", "expui/general/undo.svg"))
                .separator()
                .button(button("Expand All", "expui/general/expandAll.svg"))
                .button(button("Collapse All", "expui/general/collapseAll.svg"))
                .button(button("Settings", "expui/general/settings.svg").disabled(true))
        };
        let width = toolbar("measured").preferred_width(cx.theme());
        let across = |width: f32, toolbar: ActionToolbar| div().w(px(width)).child(toolbar);
        // As large as it needs.
        let theme = cx.theme();
        let own = |toolbar: ActionToolbar| {
            let size = toolbar.preferred_size(theme);
            div().w(px(size.width)).h(px(size.height)).child(toolbar)
        };
        let one_line = |id| five(id).layout(ToolbarLayout::OneLine);
        let lines = |id| five(id).layout(ToolbarLayout::Lines);
        let text = |id: &'static str| ActionButtonWithText::new(id, id).on_click(pressed(id));
        let equal = |id: &'static str| {
            let toolbar =
                ActionToolbar::new(id).equal_sizes().text_button(text("Run"), window, cx).text_button(text("Rebuild"), window, cx);
            toolbar.button(button("Settings", "expui/general/settings.svg"))
        };
        let menu =
            |id: &'static str, icon: &'static str| ActionButton::new(id, icon).tooltip("Show Options Menu").on_click(pressed("the menu"));
        let more = || menu("More", "expui/general/moreVertical.svg");
        let end = |toolbar: ActionToolbar| toolbar.at_the_end().button(button("Close", "expui/general/closeSmall.svg"));
        let titled = |id: &'static str| {
            ActionToolbar::new(id)
                .button(button("Refresh", "expui/general/refresh.svg"))
                .titled_separator("Tree", window, cx)
                .button(button("Expand All", "expui/general/expandAll.svg"))
                .button(button("Collapse All", "expui/general/collapseAll.svg"))
                .titled_separator("Options", window, cx)
                .button(button("Settings", "expui/general/settings.svg"))
        };
        let room = 14. + 3. * 26. + 7.;
        let boxes = |id: &'static str, names: &[&'static str], three: bool, enabled: bool| {
            let toolbar = ActionToolbar::new(id);
            let refresh = || button("Refresh", "expui/general/refresh.svg");
            let toolbar = if three || !enabled { toolbar } else { toolbar.button(refresh()) };
            let all = names.iter().enumerate().fold(toolbar, |toolbar, (index, name)| {
                let states = checked[usize::from(three)].clone();
                toolbar.check_box(*name, window, cx, move |text, _, _| {
                    let (kept, state) = (states.clone(), states.get()[index]);
                    let change = move |state, window: &mut Window| {
                        let mut all = kept.get();
                        all[index] = state;
                        set(&kept, all, window);
                    };
                    let id = (id, index);
                    let check_box = if three {
                        CheckBox::three_state(id, text, state).on_state(move |state, window, _| change(state, window))
                    } else {
                        CheckBox::new(id, text, state == Some(true)).on_toggle(move |on, window, _| change(Some(on), window))
                    };
                    check_box.enabled(enabled)
                })
            });
            all.button(button("Settings", "expui/general/settings.svg"))
        };
        let decorated = ToolbarDecorator::new("decorated", &list, cx)
            .button(DecoratorButton::Add, true, pressed("Add"))
            .button(DecoratorButton::Remove, true, pressed("Remove"))
            .button(DecoratorButton::Edit, true, pressed("Edit"))
            .button(DecoratorButton::Up, false, pressed("Up"))
            .button(DecoratorButton::Down, true, pressed("Down"));
        let buttons_only = ToolbarDecorator::buttons_only("buttons-only")
            .button(DecoratorButton::Add, true, pressed("Add"))
            .button(DecoratorButton::Remove, false, pressed("Remove"))
            .extra("expui/general/copy.svg", "Copy", true, pressed("Copy"));
        vec![
            section(
                "Toolbars",
                vec![
                    still("Horizontal", across(width, toolbar("horizontal"))),
                    still("Too narrow", across(width - 40., toolbar("narrow"))),
                    still("Vertical", div().h(px(180.)).child(toolbar("vertical").vertical())),
                ],
            )
            .note("What doesn't fit goes behind the button at the end, which shows the whole toolbar while the mouse is over it."),
            section(
                "Other layouts",
                vec![
                    still("On one line", own(one_line("line"))),
                    still("On one line, high", across(200., one_line("line-high").height(50.))),
                    still("On one line, cut off", across(80., one_line("line-cut"))),
                    still("On one line, vertical", own(one_line("line-vertical").vertical())),
                    still("In lines", across(100., lines("lines"))),
                    still("In lines, narrow", across(40., lines("lines-narrow"))),
                    still("In lines, wide", across(200., lines("lines-wide"))),
                    still("Equal", own(equal("equal").layout(ToolbarLayout::OneLine))),
                    still("Equal, in lines", across(160., equal("equal-lines").layout(ToolbarLayout::Lines))),
                ],
            )
            .note("A toolbar on one line is cut off where its room ends. One in lines is as high as it needs, but has no more than about three."),
            section(
                "At the end",
                vec![
                    still("More", across(220., five("more").more(more()))),
                    still(
                        "More, with its own icon",
                        across(220., five("more-own").more(menu("Gear", "expui/general/settings.svg").dropdown(true))),
                    ),
                    still("More, too narrow", across(150., five("more-narrow").more(more()))),
                    still("More, on one line", across(220., one_line("more-line").more(more()))),
                    still("At the end", across(220., end(five("end")))),
                    still("At the end, on one line", across(220., end(one_line("end-line")))),
                    still("At the end, in lines", across(120., end(lines("end-lines")))),
                    still("At the end, cut off", across(100., end(one_line("end-cut")))),
                ],
            )
            .note("The button with the three dots has the actions that aren't on the toolbar."),
            section(
                "Check boxes",
                vec![
                    still("Of two states", own(boxes("two", &["Amend", "Sign off"], false, true))),
                    still("Disabled", own(boxes("two-disabled", &["Amend", "Sign off"], false, false))),
                    still("With three states", own(boxes("three", &["All changes", "None", "Some"], true, true))),
                ],
            ),
            section(
                "Separators and sizes",
                vec![
                    still("Titled separators", own(titled("titled"))),
                    still("Titled separators, vertical", own(titled("titled-vertical").vertical())),
                    still("Small", own(five("small").small())),
                    still("Small, vertical", own(five("small-vertical").small().vertical())),
                    still("Large buttons", own(five("large").button_size(gpui::size(30., 30.)))),
                    still("Low buttons", own(five("low").button_size(gpui::size(16., 16.)))),
                    still("Buttons further apart", own(five("apart").button_insets(4., 3.))),
                    still("No room for the arrow", across(room, five("arrow").no_room_for_arrow())),
                    still("Room for the arrow", across(room, five("arrow-room"))),
                ],
            )
            .note("The small one goes into the middle of something else. Its buttons have no background with the mouse over them."),
            section(
                "Over a list or table",
                vec![
                    still("With a list", div().w(px(320.)).h(px(180.)).child(decorated)),
                    still("Buttons only", div().w(px(200.)).h(px(40.)).child(buttons_only)),
                ],
            ),
        ]
    })
}

const SHOWN_AS: [(&str, &str); 3] =
    [("List", "expui/general/show.svg"), ("Tree", "expui/general/edit.svg"), ("Table", "expui/general/settings.svg")];

pub fn other_buttons(_: &mut Window, cx: &mut App) -> Content {
    let chosen = kept([Some(0), Some(0), Some(1), Some(0), None, Some(0), Some(0), Some(0)]);
    let switches = kept([true, false]);
    // One for the look and one for the list, as a combo box has one place.
    let many = ["many", "many-open", "many-icons", "many-icons-open"].map(|id| {
        cx.new(|cx| {
            let icons = [("Grid", "expui/general/filter.svg")].into_iter().chain(SHOWN_AS).filter(|_| id.contains("icons"));
            let icons: Vec<_> = icons.collect();
            let named = |name: &'static str| {
                let segment = Segment::text(name).enabled(name != "Table");
                match icons.iter().find(|(text, _)| *text == name) {
                    Some((_, icon)) => segment.with_icon(*icon),
                    None => segment,
                }
            };
            let segments = ["List", "Tree", "Table", "Grid", "Board", "Chart", "Map"].map(named);
            SegmentedChoice::new(id, segments.into(), Some(0), cx)
        })
    });
    Content::new(move |_, _| {
        let segments = |icons: bool, texts: bool| -> Vec<Segment> {
            SHOWN_AS
                .map(|(text, icon)| match (icons, texts) {
                    (true, false) => Segment::icon(icon).help(HelpTooltip::new(text)),
                    (true, true) => Segment::text(text).with_icon(icon),
                    _ => Segment::text(text),
                })
                .into()
        };
        let segmented = |id: &'static str, index: usize, segments: Vec<Segment>| {
            let chosen = chosen.clone();
            SegmentedButton::new(id, segments, chosen.get()[index]).on_select(move |segment, window, _| {
                let mut all = chosen.get();
                all[index] = Some(segment);
                set(&chosen, all, window);
            })
        };
        let outlined = |id, index, outline| segmented(id, index, segments(false, true)).outline(Some(outline));
        let mut last_disabled = segments(false, true);
        last_disabled[2] = Segment::text(SHOWN_AS[2].0).enabled(false);
        let mut four = segments(false, true);
        four.push(Segment::text("Grid"));
        let switch = |id: &'static str, index: usize| {
            let switches = switches.clone();
            OnOffButton::new(id, switches.get()[index]).on_toggle(move |turned, window, _| {
                let mut on = switches.get();
                on[index] = turned;
                set(&switches, on, window);
            })
        };
        vec![
            section(
                "Segmented button",
                vec![
                    // The mouse is on the second segment.
                    control("Three segments", segmented("segmented-icons", 0, segments(true, false))).mouse_at(75., 11.),
                    control("Texts", segmented("segmented-texts", 1, segments(false, true))).mouse_at(87., 11.),
                    control("Texts and icons", segmented("segmented-both", 2, segments(true, true))).mouse_at(114., 11.),
                    control("One disabled", segmented("segmented-one-disabled", 3, last_disabled)).mouse_at(87., 11.),
                    control("None chosen", segmented("segmented-none", 4, segments(false, true))).mouse_at(87., 11.),
                    control("As wide as its place", segmented("segmented-wide", 5, four).width(301.)).mouse_at(113., 11.),
                    control("An error", outlined("segmented-error", 6, Outline::Error)).mouse_at(87., 11.),
                    control("A warning", outlined("segmented-warning", 7, Outline::Warning)).mouse_at(87., 11.),
                    control("Disabled", SegmentedButton::new("segmented-disabled", segments(false, true), Some(0)).enabled(false)),
                    control("Icons, disabled", SegmentedButton::new("segmented-off", segments(true, false), Some(0)).enabled(false)),
                    control("More than six", many[0].clone()),
                    opens("More than six, open", many[1].clone()),
                    control("More than six with icons", many[2].clone()),
                    opens("More than six with icons, open", many[3].clone()),
                ],
            )
            .note("Tab reaches it, and Left and Right select. With more than six choices a form shows a combo box."),
            section(
                "Pill button",
                vec![
                    control("Regular", PillButton::new("pill", "Update").on_click(|_, _, cx| say("Pressed Update", cx))),
                    control("Disabled", PillButton::new("pill-disabled", "Updating…").enabled(false)),
                    still(
                        "On a dark header",
                        div().p(px(6.)).bg(gpui::rgb(0x27282E)).child(PillButton::new("pill-dark", "Update").on_dark(true)),
                    ),
                ],
            ),
            section(
                "On/off switch",
                vec![
                    control("On", switch("on", 0)),
                    control("Off", switch("off", 1)),
                    control("On, disabled", OnOffButton::new("on-disabled", true).enabled(false)),
                    control("Off, disabled", OnOffButton::new("off-disabled", false).enabled(false)),
                ],
            ),
        ]
    })
}

pub fn toolbar_combos(_: &mut Window, _: &mut App) -> Content {
    Content::new(|_, cx| {
        const LONG: &str = "workbench-with-a-long-name";
        const MAIN: &str = "<html>jolt on <b>main</b></html>";
        const LONG_HTML: &str = "<html>workbench-with-a <b>long name</b></html>";
        let highlight = cx.theme().color_or("Banner.infoBackground", 0x25324D);
        let plain = |name: &'static str, text: &'static str| {
            ToolbarCombo::button(name, text).takes_focus().on_click(|bounds, window, cx| {
                choose_from(&["workbench", "gallery", "website"], bounds.bottom_left(), ListStyle::default(), window, cx)
            })
        };
        let split = |name: &'static str, text: &'static str| {
            ToolbarCombo::split(name, text).takes_focus().on_click(|_, _, cx| say("Pressed its text", cx)).on_expand(
                |bounds, window, cx| {
                    choose_from(&["Application", "Tests", "Server"], bounds.bottom_left(), ListStyle::default(), window, cx)
                },
            )
        };
        let folder = |combo: ToolbarCombo| combo.left_icon(icon("expui/nodes/folder.svg"), 16);
        let both = |combo: ToolbarCombo| {
            folder(combo).left_icon(icon("expui/nodes/class.svg"), 16).icon_gap(4).right_icon(icon("expui/nodes/method.svg"), 16)
        };
        vec![
            section(
                "Combo buttons",
                vec![
                    control("Regular", folder(plain("combo", "Workbench"))),
                    control("Text only", plain("combo-text", "Workbench")),
                    control("Icons at both ends", both(plain("combo-icons", "Workbench"))),
                    control("Highlighted", folder(plain("combo-highlighted", "Workbench")).highlight(highlight)),
                    control("Without a chevron", folder(plain("combo-no-chevron", "Workbench")).chevron(false)),
                    control("Too narrow", folder(plain("combo-narrow", LONG)).width(120)),
                    control("Far too narrow", folder(plain("combo-narrower", LONG)).width(70)),
                    control("Disabled", folder(plain("combo-disabled", "Workbench")).enabled(false)),
                    still("Its popup open", folder(plain("combo-open", "Workbench")).popup_shown(true)),
                ],
            )
            .note("What the main toolbar shows for the project, the branch and the selected file."),
            section(
                "Split buttons",
                vec![
                    control("Regular", folder(split("split", "Workbench"))).mouse_at(12., 12.),
                    control("Regular, over the arrow", folder(split("split-arrow", "Workbench"))).mouse_at(127., 12.),
                    control("Text only", split("split-text", "Workbench")).mouse_at(12., 12.),
                    control("Icon only", folder(split("split-icon", ""))).mouse_at(12., 12.),
                    control("Icons at both ends", both(split("split-icons", "Workbench"))).mouse_at(12., 12.),
                    control("Too narrow", folder(split("split-narrow", LONG)).width(120)).mouse_at(12., 12.),
                    control("Disabled", folder(split("split-disabled", "Workbench")).enabled(false)).mouse_at(12., 12.),
                    still("Its popup open", folder(split("split-open", "Workbench")).popup_shown(true)),
                ],
            )
            .note("The text does something, the chevron opens a popup."),
            section(
                "HTML texts",
                vec![
                    control("Bold part", folder(plain("combo-bold", MAIN))),
                    control("Gray part", folder(plain("combo-gray", "<html>jolt <span style=\"color:gray\">on main</span></html>"))),
                    control("Slanted", folder(plain("combo-slanted", "<html><i>jolt</i> &amp; more</html>"))),
                    control("A link", folder(plain("combo-link", "<html>jolt on <a href=\"x\">main</a></html>"))),
                    control("Own color", folder(plain("combo-own-color", MAIN)).foreground(gpui::rgb(0xC03030).into())),
                    control("All bold", folder(plain("combo-all-bold", "<html><b>workbench with a wide name</b></html>"))),
                    control("One word", folder(plain("combo-word", "<html><b>Workbench</b></html>"))),
                    control("Two lines", folder(plain("combo-lines", "<html>jolt<br>main</html>"))),
                    control("Too narrow", folder(plain("combo-html-narrow", LONG_HTML)).width(120)),
                    control("Disabled", folder(plain("combo-html-disabled", MAIN)).enabled(false)),
                ],
            )
            .note("A button is as wide as its text without the bold parts. One that doesn't fit is wrapped, not cut with dots."),
            section(
                "Split, HTML texts",
                vec![
                    control("Bold part", folder(split("split-bold", MAIN))).mouse_at(12., 12.),
                    control("Too narrow", folder(split("split-html-narrow", LONG_HTML)).width(120)).mouse_at(12., 12.),
                ],
            ),
        ]
    })
}

pub fn links(_: &mut Window, _: &mut App) -> Content {
    let open = |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
        let (origin, style) = DropDownLink::list_place(bounds, cx);
        choose_from(&["Current file", "All open files", "Project"], origin, style, window, cx);
    };
    Content::new(move |_, cx| {
        let icon = "expui/status/info.svg";
        let text = |text: &'static str| LabelPart::Text(text.into());
        vec![
            section(
                "Link labels",
                vec![
                    control("Regular", LinkLabel::new("link", "Configure…").on_click(pressed("Configure…"))),
                    control("Action link", LinkLabel::new("action", "Reset to defaults").action().on_click(pressed("Reset to defaults"))),
                    control("To a web page", BrowserLink::new("external", "Learn more", "https://jolteditor.com")),
                    control("Disabled", LinkLabel::new("disabled", "Configure…").disabled(true)),
                ],
            ),
            section(
                "In banners and texts",
                vec![
                    control("Hyperlink label", HyperlinkLabel::new("hyperlink", "Reload project").on_click(pressed("Reload project"))),
                    control(
                        "Within a text",
                        HyperlinkLabel::within("hyperlink-within", "Powered by <hyperlink>open-source software</hyperlink>")
                            .on_click(pressed("open-source software")),
                    ),
                ],
            ),
            section(
                "Underlined under the mouse",
                vec![control("Hover link", LinkLabel::blue("blue", "Remove content entry", cx).on_click(pressed("Remove content entry")))],
            ),
            section(
                "Drop-down link",
                vec![
                    control("Closed", DropDownLink::new("drop-down", "Scope: Project", open)),
                    opens("Open", DropDownLink::new("drop-down-open", "Scope: Project", open)),
                ],
            ),
            section(
                "Label with links",
                vec![
                    draggable(
                        "Two lines",
                        LinkedLabel::new("linked", icon)
                            .line(vec![
                                text("The project uses "),
                                LabelPart::link("rust-analyzer", pressed("rust-analyzer")),
                                text(" 1.92."),
                            ])
                            .line(vec![text("It has not been indexed yet.")]),
                    )
                    .mouse_at(160., 8.)
                    .then_mouse_at(80., 24.),
                ],
            ),
        ]
    })
}

/// The toolbar that shows over text selected with the mouse.
#[derive(Default)]
struct OverSelection {
    shown: Option<(Entity<HintToolbar>, [Subscription; 3])>,
}

impl OverSelection {
    fn show(&mut self, under: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let buttons = vec![
            HintButton::new("hint-actions", "Show Actions").icon("expui/codeInsight/intentionBulb.svg").menu(),
            HintButton::new("hint-extract", "Extract").menu(),
            HintButton::new("hint-comment", "Comment").icon("expui/codeInsight/inlayRenameInComments.svg"),
            HintButton::new("hint-refresh", "Refresh").icon("expui/general/refresh.svg").enabled(false),
            HintButton::new("hint-more", "More").icon("expui/general/moreVertical.svg").menu(),
        ];
        let place = window.bounds().origin + under.bottom_left() + gpui::point(px(0.), px(2.));
        let this = cx.weak_entity();
        let press = move |toolbar: &Entity<HintToolbar>, id: SharedString, window: &mut Window, cx: &mut App| {
            let rows: &[&'static str] = match id.as_ref() {
                "hint-actions" => &["Remove the unused variable", "Change its name"],
                "hint-extract" => &["Method…", "Variable…", "Constant…"],
                "hint-more" => &["Don't Show"],
                _ => &[],
            };
            let this = this.clone();
            if rows.is_empty() {
                this.update(cx, |this, cx| this.close(cx)).ok();
                return say("Pressed Comment", cx);
            }
            let entries = rows.iter().map(|text| ListEntry::Item(ListItem::new(*text, *text))).collect();
            let menu = HintToolbar::menu(toolbar, entries, |_, _| false, cx);
            let perform = move |text: SharedString, _: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| this.close(cx)).ok();
                say(format!("Chose {text}"), cx);
            };
            HintToolbar::show_menu(toolbar, id, menu, perform, |_| {}, window, cx);
        };
        let toolbar = HintToolbar::open(buttons, "Gallery", |_| place, press, window, cx);
        self.shown = Some((toolbar, watch(window, cx)));
    }
}

/// The same with toggles, as Markdown files have it: a menu of levels that stays open, and buttons that show what is on.
struct Styles {
    shown: Option<(Entity<HintToolbar>, [Subscription; 3])>,
    level: usize,
    on: Vec<SharedString>,
}

/// The levels, and how much larger than the menus' small font each is, in bold or not.
const LEVELS: [(&str, f32, bool); 5] =
    [("Normal", 0., false), ("Title", 5., true), ("Subtitle", 3., true), ("Heading 1", 2., true), ("Heading 2", 0., true)];

impl Styles {
    fn buttons(&self) -> Vec<HintButton> {
        let toggle = |id: &'static str, icon: &'static str| HintButton::new(id, id).icon(icon).selected(self.on.iter().any(|on| on == id));
        vec![
            HintButton::new("hint-level", LEVELS[self.level].0).menu().arrow().selected(true),
            toggle("Bold", "expui/editorActions/bold.svg").separated(),
            toggle("Italic", "expui/editorActions/italic.svg"),
            toggle("Code", "expui/editorActions/codeSpan.svg"),
            HintButton::new("hint-link", "Link").icon("expui/editorActions/link.svg").enabled(false),
            toggle("List", "expui/editorActions/bulletList.svg").separated(),
        ]
    }

    fn levels(&self, cx: &App) -> Vec<ListEntry> {
        let theme = cx.theme();
        let font = |bigger: f32, bold: bool| ItemFont {
            font: gpui::Font {
                weight: if bold { FontWeight::BOLD } else { FontWeight::NORMAL },
                ..jolt_ui::fonts::ui_font(&theme.ui_font_family)
            },
            size: Some(theme.ui_font_size + px(bigger - 2.)),
            counts: true,
        };
        let row = |(index, (name, bigger, bold)): (usize, (&'static str, f32, bool))| {
            let mut item = ListItem::new(index.to_string(), name).toggle(index == self.level);
            item.font = Some(font(bigger, bold));
            if index > 0 {
                item.secondary = Some(format!("(H{index})").into());
                item.secondary_font = Some(font(0., false));
            }
            ListEntry::Item(item)
        };
        LEVELS.into_iter().enumerate().map(row).collect()
    }

    fn show(&mut self, under: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let place = window.bounds().origin + under.bottom_left() + gpui::point(px(0.), px(2.));
        let this = cx.weak_entity();
        let press = move |toolbar: &Entity<HintToolbar>, id: SharedString, window: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| match id.as_ref() {
                "hint-level" => this.show_levels(toolbar, id, window, cx),
                _ => {
                    match this.on.iter().position(|on| *on == id) {
                        Some(at) => _ = this.on.remove(at),
                        None => this.on.push(id),
                    }
                    this.renew(window, cx);
                }
            })
            .ok();
        };
        let toolbar = HintToolbar::open(self.buttons(), "Gallery", |_| place, press, window, cx);
        toolbar.update(cx, |toolbar, _| toolbar.open_menus_by_click());
        self.shown = Some((toolbar, watch(window, cx)));
    }

    fn show_levels(&mut self, toolbar: &Entity<HintToolbar>, id: SharedString, window: &Window, cx: &mut Context<Self>) {
        let (this, handle) = (cx.weak_entity(), window.window_handle());
        let choose = move |id: SharedString, window: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| {
                this.level = id.parse().unwrap_or(0);
                this.renew(window, cx);
            })
            .ok();
        };
        let (perform, this) = (choose.clone(), cx.weak_entity());
        let toggles = Toggles::new(
            move |id, cx| _ = handle.update(cx, |_, window, cx| perform(id, window, cx)),
            move |cx| this.read_with(cx, |this, cx| this.levels(cx)).ok(),
        );
        let entries = self.levels(cx);
        let menu = cx.new(|cx| {
            let mut menu = ListPopup::new(None, entries, cx).with_style(ListStyle { bordered_icons: true, ..ListStyle::actions() });
            menu.set_toggles(toggles);
            menu
        });
        HintToolbar::show_menu_under_button(toolbar, id, menu, choose, window, cx);
    }

    fn renew(&mut self, window: &Window, cx: &mut Context<Self>) {
        let buttons = self.buttons();
        if let Some((toolbar, _)) = &self.shown {
            toolbar.update(cx, |toolbar, cx| toolbar.set_buttons(buttons, window, cx));
        }
    }
}

impl Owner for Styles {
    fn key(&mut self, key: &gpui::Keystroke, _: &mut Window, cx: &mut Context<Self>) -> bool {
        let closes = key.key == "escape";
        if closes {
            self.close(cx);
        }
        closes
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if let Some((toolbar, _)) = self.shown.take() {
            toolbar.update(cx, |toolbar, cx| toolbar.close(cx));
        }
    }

    fn has_focus(&self, cx: &mut App) -> bool {
        self.shown.as_ref().is_some_and(|(toolbar, _)| toolbar.read(cx).open_menu().is_some())
    }
}

impl Owner for OverSelection {
    fn key(&mut self, key: &gpui::Keystroke, _: &mut Window, cx: &mut Context<Self>) -> bool {
        let closes = key.key == "escape";
        if closes {
            self.close(cx);
        }
        closes
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if let Some((toolbar, _)) = self.shown.take() {
            toolbar.update(cx, |toolbar, cx| toolbar.close(cx));
        }
    }

    fn has_focus(&self, cx: &mut App) -> bool {
        self.shown.as_ref().is_some_and(|(toolbar, _)| toolbar.read(cx).open_menu().is_some())
    }
}

/// Toolbars that fade in over what they are on.
pub fn floating_toolbars(_: &mut Window, cx: &mut App) -> Content {
    let toolbar = |id: &'static str, few: bool| {
        FloatingToolbar::new(move |_, cx| {
            let button = |name: &'static str, icon: &'static str| {
                ActionButton::new(SharedString::from(format!("{id}-{name}")), icon)
                    .tooltip(name)
                    .on_click(move |_, _, cx| say(format!("Pressed {name}"), cx))
            };
            let pushed = current_theme::action_button::pressed_background(cx.theme());
            let toolbar = ActionToolbar::new(id).button(button("Refresh", "expui/general/refresh.svg"));
            if few {
                return toolbar;
            }
            toolbar
                .button(button("Expand", "expui/general/expandAll.svg"))
                .separator()
                .button(button("Collapse", "expui/general/collapseAll.svg").pushed(true, pushed, gpui::transparent_black()))
                .button(button("Settings", "expui/general/settings.svg").disabled(true))
        })
    };
    let shown = cx.new(|_| toolbar("shown", false).still_at(1.));
    let fading = cx.new(|_| toolbar("fading", false).still_at(0.5));
    let opaque = cx.new(|_| toolbar("opaque", false).background_alpha(TRANSLUCENT_BACKGROUND_ALPHA).still_at(1.));
    let bare = cx.new(|_| toolbar("bare", false).background_alpha(0.).still_at(1.));
    let one = cx.new(|_| toolbar("one", true).still_at(1.));
    let tried = [cx.new(|_| toolbar("tried-one", true).auto_hides()), cx.new(|_| toolbar("tried", false).auto_hides())];
    let focus = cx.focus_handle();
    let selected = cx.new(|_| OverSelection::default());
    let styles = cx.new(|_| Styles { shown: None, level: 0, on: vec!["Italic".into()] });
    Content::new(move |_, cx| {
        let theme = cx.theme();
        let background = theme.scheme_attributes("TEXT").and_then(|text| text.background).map(jolt_ui::hsla).unwrap_or_default();
        let stripe = gpui::rgb(0x3574F0);
        // Something for the background to let through.
        let on = |width: f32, height: f32| {
            let stripe = div().absolute().top_0().left(px(60.)).w(px(40.)).h_full().bg(stripe);
            div().relative().flex_none().w(px(width)).h(px(height)).bg(background).child(stripe)
        };
        let over = |toolbar: &Entity<FloatingToolbar>| {
            on(240., 80.).child(div().absolute().top(px(20.)).right(px(20.)).child(toolbar.clone())).into_any_element()
        };
        let pane = on(500., 160.).track_focus(&focus).cursor_text();
        vec![
            section(
                "Pictures",
                vec![
                    control("Shown", over(&shown)),
                    still("Fading", over(&fading)),
                    still("Nearly opaque", over(&opaque)),
                    still("No background", over(&bare)),
                    still("One", over(&one)),
                ],
            ),
            section("Over a pane", vec![still("Two that come with the mouse", with_floating_toolbars(pane, tried.to_vec(), 0.))])
                .note("Move the mouse over it. They go after a while without the mouse over them, and at once by Escape after a click."),
            section(
                "Over selected text",
                vec![
                    opened("With menus", {
                        let selected = selected.clone();
                        move |bounds, window, cx| {
                            selected.update(cx, |this, cx| match this.shown {
                                Some(_) => this.close(cx),
                                None => this.show(bounds, window, cx),
                            })
                        }
                    })
                    .on_press_elsewhere({
                        let selected = selected.clone();
                        move |cx| selected.update(cx, |this, cx| this.close(cx))
                    }),
                    opened("With toggles", {
                        let styles = styles.clone();
                        move |bounds, window, cx| {
                            styles.update(cx, |this, cx| match this.shown {
                                Some(_) => this.close(cx),
                                None => this.show(bounds, window, cx),
                            })
                        }
                    })
                    .on_press_elsewhere({
                        let styles = styles.clone();
                        move |cx| styles.update(cx, |this, cx| this.close(cx))
                    }),
                ],
            )
            .note(
                "The mouse opens the menus of the first by resting on their buttons, and Tab and Shift+Tab go from one menu to the \
                 next. The second one's menu opens by a click, and stays open for another choice.",
            ),
        ]
    })
}
