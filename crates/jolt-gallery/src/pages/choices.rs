//! What chooses from a few values.

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, Focusable as _, IntoElement, ParentElement as _, Pixels, Render, SharedString,
    Styled as _, Window, div, px,
};
use jolt_ui::button::Button;
use jolt_ui::checkbox::{CheckBox, RadioGroup};
use jolt_ui::combo_box::{ComboBox, ItemEnd, ItemKind};
use jolt_ui::combo_box_button::ComboBoxButton;
use jolt_ui::combo_box_label::ComboBoxLabel;
use jolt_ui::field_extensions::Extension;
use jolt_ui::form_layout::{Cell, Row};
use jolt_ui::list_popup::{ListEntry, ListItem};
use jolt_ui::marked_label::{Marked, MarkedLabel};
use jolt_ui::multi_select_combo_box::{MultiSelectComboBox, SelectionChanged};
use jolt_ui::rating_block::RatingBlock;
use jolt_ui::rating_field::RatingField;
use jolt_ui::slider::Slider;
use jolt_ui::{ActiveTheme as _, current_theme, icon};

use super::{LETTERS, kept, open_list, say_choice, set};
use crate::gallery::{Content, say};
use crate::specimen::{control, focusable, lettered, opens, opens_at_end, section, still};

pub fn checkboxes(_: &mut Window, _: &mut App) -> Content {
    let (on, off, chosen) = (kept(true), kept(false), kept(0));
    let states = kept([Some(true), None, Some(false)]);
    let (letter, chosen_way) = (kept(true), kept(0));
    let chosen_later = kept(None::<usize>);
    Content::new(move |window, cx| {
        let (group, ways) = (RadioGroup::default(), RadioGroup::default());
        let (info, foreground) = (current_theme::window::info_foreground(cx.theme()), current_theme::window::foreground(cx.theme()));
        let checkbox = |id: &'static str, text: &'static str, value: &std::rc::Rc<std::cell::Cell<bool>>| {
            let value = value.clone();
            CheckBox::new(id, text, value.get()).on_toggle(move |on, window, _| set(&value, on, window))
        };
        let three = |id: &'static str, index: usize| {
            let states = states.clone();
            CheckBox::three_state(id, "Show in the tree", states.get()[index]).on_state(move |state, window, _| {
                let mut all = states.get();
                all[index] = state;
                set(&states, all, window);
            })
        };
        let way = |index: usize, text: &'static str| {
            let chosen = chosen_way.clone();
            CheckBox::radio(("way", index), text, chosen.get() == index)
                .in_group(&ways)
                .on_toggle(move |_, window, _| set(&chosen, index, window))
        };
        let radio = |index: usize, text: &'static str| {
            let chosen = chosen.clone();
            CheckBox::radio(("radio", index), text, chosen.get() == index)
                .in_group(&group)
                .on_toggle(move |_, window, _| set(&chosen, index, window))
        };
        let found = |text: &'static str, ranges: &[std::ops::Range<usize>]| MarkedLabel::new(Marked::new(text, ranges.to_vec()));
        let with_setting = found("Show zoom indicator", &[5..9]).code(Marked::new("editor.show.zoom.indicator", vec![12..16]));
        let undecided = RadioGroup::default();
        let later = |index: usize, text: &'static str| {
            let chosen = chosen_later.clone();
            CheckBox::radio(("later", index), text, chosen.get() == Some(index))
                .in_group(&undecided)
                .on_toggle(move |_, window, _| set(&chosen, Some(index), window))
        };
        vec![
            section(
                "Check boxes",
                vec![
                    control("Checked", checkbox("checked", "Show line numbers", &on)),
                    control("Unchecked", checkbox("unchecked", "Show whitespace", &off)),
                    control("Checked, disabled", CheckBox::new("checked-disabled", "Show line numbers", true).enabled(false)),
                    control("Unchecked, disabled", CheckBox::new("unchecked-disabled", "Show whitespace", false).enabled(false)),
                ],
            ),
            section(
                "Three states",
                vec![
                    control("All", three("all", 0)),
                    control("Some", three("some", 1)),
                    control("None", three("none", 2)),
                    control("All, disabled", CheckBox::three_state("all-disabled", "Show in the tree", Some(true)).enabled(false)),
                    control("Some, disabled", CheckBox::three_state("some-disabled", "Show in the tree", None).enabled(false)),
                    control("None, disabled", CheckBox::three_state("none-disabled", "Show in the tree", Some(false)).enabled(false)),
                ],
            )
            .note("A click goes from checked to clear, to the third state, and back to checked."),
            section(
                "Text",
                vec![
                    still("Bold part", CheckBox::new("bold", "Delete branch master", true).bold(14..20)),
                    still("Note", CheckBox::new("note", "Compact mode", false).note("  Restart needed", info)),
                    still("More lines", CheckBox::new("lines", "Search in comments", true).more_lines(vec!["and in strings".into()])),
                    still("Not working yet", CheckBox::new("unported", "Safe delete", false).unported()),
                ],
            ),
            section(
                "What a search found",
                vec![
                    still("Check box", CheckBox::new("found", "Show zoom indicator", true).marked(found("Show zoom indicator", &[5..9]))),
                    still(
                        "Check box with its setting",
                        CheckBox::new("found-setting", "Show zoom indicator", false).marked(with_setting.clone()),
                    ),
                    still("Label", found("Line number's font delta:", &[0..4]).render(foreground, window, cx)),
                    still("Label with its setting", with_setting.render(foreground, window, cx)),
                ],
            ),
            section(
                "Radio buttons",
                vec![
                    control("Selected", radio(0, "In the project")),
                    control("Not selected", radio(1, "In a folder")),
                    control("Selected, disabled", CheckBox::radio("radio-disabled", "In a scope", true).enabled(false)),
                    control("Not selected, disabled", CheckBox::radio("radio-off-disabled", "In a scope", false).enabled(false)),
                ],
            )
            .note("Tab reaches the selected one of a group, and the arrow keys select another."),
            section(
                "None selected yet",
                vec![control("First", later(0, "Merge")), control("Second", later(1, "Rebase")), control("Third", later(2, "Squash"))],
            )
            .note("Tab reaches the first one."),
            section(
                "Letters",
                vec![
                    lettered("Check box", checkbox("letter", "Open results in new ta\u{1B}b", &letter)),
                    lettered("Selected radio button", way(0, "\u{1B}First match")),
                    lettered("Radio button", way(1, "\u{1B}Last match")),
                    lettered("Disabled", CheckBox::new("letter-disabled", "Whole \u{1B}words", false).enabled(false)),
                ],
            )
            .note(LETTERS),
        ]
    })
}

pub fn multi_select(_: &mut Window, cx: &mut App) -> Content {
    const LANGUAGES: [&str; 6] = ["Java", "Kotlin", "Python", "Go", "Rust", "TypeScript"];
    let mut combo = |chosen: usize, width: Option<f32>| -> Entity<MultiSelectComboBox> {
        cx.new(|cx| {
            let mut combo = MultiSelectComboBox::new(LANGUAGES.map(SharedString::from).to_vec(), cx);
            combo.set_selected(&(0..chosen).collect::<Vec<_>>(), cx);
            if let Some(width) = width {
                combo.lay_out(width, cx);
            }
            cx.subscribe_self(|combo: &mut MultiSelectComboBox, _: &SelectionChanged, cx| {
                let chosen: Vec<_> = combo.selected().iter().map(|&index| combo.items()[index].as_ref()).collect();
                say(if chosen.is_empty() { "Nothing chosen".into() } else { format!("Chosen: {}", chosen.join(", ")) }, cx);
            })
            .detach();
            combo
        })
    };
    let [two, none, all, disabled] = [2, 0, 6, 2].map(|chosen| combo(chosen, None));
    let (wide, narrow) = (combo(2, Some(300.)), combo(3, Some(150.)));
    let open = [2, 0, 5].map(|chosen| combo(chosen, None));
    disabled.update(cx, |combo, cx| combo.set_enabled(false, cx));
    Content::new(move |_, cx| {
        let [with_two, with_none, with_five] = open.clone();
        let focusable = |name: &'static str, combo: &Entity<MultiSelectComboBox>| {
            let focus = combo.read(cx).focus_handle(cx);
            focusable(name, combo.clone()).focused_by(focus)
        };
        vec![
            section(
                "Boxes",
                vec![
                    focusable("Two selected", &two),
                    focusable("Nothing selected", &none),
                    focusable("Everything selected", &all),
                    focusable("Disabled", &disabled),
                    focusable("Wide", &wide),
                    focusable("Too narrow", &narrow),
                ],
            ),
            section(
                "Lists",
                vec![
                    opens_at_end("Open", with_two),
                    opens_at_end("Open with everything", with_none),
                    opens_at_end("Open with one left", with_five),
                ],
            ),
        ]
    })
}

/// Items with icons, the last one after a line.
const ICONS: [(&str, &str); 11] = [
    ("Default icon", "toolbar/unknown"),
    ("Add", "general/add"),
    ("Remove", "general/remove"),
    ("Edit", "general/edit"),
    ("Filter", "general/filter"),
    ("Find", "general/search"),
    ("Gear plain", "general/settings"),
    ("List files", "general/listFiles"),
    ("Export", "general/export"),
    ("Import", "general/import"),
    ("Unlock", "general/unlocked"),
];

pub fn combo_boxes(_: &mut Window, cx: &mut App) -> Content {
    let vendors = [0, 1, 3, 0].map(|selected| {
        let items =
            [("Any", ItemKind::Fixed), ("<Custom...>", ItemKind::New), ("Amazon", ItemKind::Fixed), ("My vendor", ItemKind::Editable)];
        cx.new(|cx| {
            let mut combo = ComboBox::with_editable_items(items.map(|(text, kind)| (text.into(), kind)).to_vec(), selected, cx);
            combo.set_width(160.);
            combo
        })
    });
    let names = || ["Rust", "TypeScript", "Python", "Go"].map(SharedString::from).to_vec();
    let mut combo = |change: &dyn Fn(&mut ComboBox, &mut gpui::Context<ComboBox>)| -> Entity<ComboBox> {
        cx.new(|cx| {
            let mut combo = ComboBox::new(names(), 0, cx);
            change(&mut combo, cx);
            combo
        })
    };
    let regular = combo(&|_, _| {});
    let with_list = [combo(&|_, _| {}), combo(&|combo, _| combo.set_list_popup())];
    let disabled = combo(&|combo, cx| combo.set_enabled(false, cx));
    let error = combo(&|combo, cx| combo.set_error(true, cx));
    // One for the look and one for the list, as a combo box has one place.
    let mut twice = |change: &dyn Fn(&mut ComboBox, &mut gpui::Context<ComboBox>)| [combo(change), combo(change)];
    let icons = twice(&|combo, cx| {
        let icon = |name: &str| Some(SharedString::from(format!("expui/fileTypes/{name}.svg")));
        combo.set_icons(vec![icon("text"), icon("text"), icon("text"), icon("text")], cx);
    });
    let secondary = twice(&|combo, cx| combo.set_secondary(vec![Some("Recommended".into()), None, None, None], cx));
    let versions = |combo: &mut ComboBox, cx: &mut gpui::Context<ComboBox>| {
        combo.set_ends(["1.92", "6.0", "3.14", "1.26"].map(|text| ItemEnd { icon: None, text: text.into() }).to_vec(), cx);
    };
    let ends = twice(&versions);
    let [narrow, _] = twice(&|combo, cx| {
        versions(combo, cx);
        combo.set_selected(1, cx);
        combo.set_width(110.);
    });
    let grouped = twice(&|combo, _| {
        combo.set_list_popup();
        combo.set_separators(vec![(2, "Interpreted and others".into())]);
    });
    let searched = cx.new(|cx| {
        let items = ["community", "platform tools", "website", "updates", "packages", "tools for tests"];
        let mut combo = ComboBox::new(items.map(SharedString::from).to_vec(), 0, cx);
        combo.set_speed_search();
        combo.set_default_renderer();
        combo.set_may_be_narrow();
        combo
    });
    let editable = cx.new(|cx| ComboBox::editable(names(), "Rust 2024", cx));
    let editable_disabled = cx.new(|cx| {
        let mut combo = ComboBox::editable(names(), "Rust 2024", cx);
        combo.set_enabled(false, cx);
        combo
    });
    // With its button in the field, which shows the item and can't be edited.
    let mut fixed = |change: &dyn Fn(&mut ComboBox, &mut gpui::Context<ComboBox>)| {
        cx.new(|cx| {
            let icons = ICONS.map(|(_, name)| Some(SharedString::from(format!("expui/{name}.svg"))));
            let mut combo = ComboBox::new(ICONS.map(|(text, _)| text.into()).to_vec(), 5, cx);
            let tooltip = jolt_ui::help_tooltip::HelpTooltip::new("Browse… (⇧⏎)");
            combo.set_icons(icons.to_vec(), cx);
            combo.set_separators(vec![(10, "".into())]);
            combo.set_list_popup();
            combo.set_speed_search();
            combo.set_fixed_field(Extension::action("expui/inline/browse.svg", tooltip, |_, cx| say("Browse", cx)));
            combo.set_width(406.);
            change(&mut combo, cx);
            combo
        })
    };
    let fixed = [fixed(&|_, _| {}), fixed(&|combo, cx| combo.set_enabled(false, cx)), fixed(&|_, _| {})];
    let open = |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
        let entries = ["Error", "Warning", "Weak warning"].map(|text| ListEntry::Item(ListItem::new(text, text)));
        let origin = ComboBoxButton::popup_point(bounds, cx);
        open_list(None, entries.into(), origin, Default::default(), window, say_choice, cx);
    };
    Content::new(move |_, _| {
        let warning = || Some(icon("expui/status/warning.svg"));
        let label = |text: &'static str, is_enabled: bool| div().w(px(140.)).h(px(24.)).child(ComboBoxLabel::new(text).enabled(is_enabled));
        vec![
            section(
                "Combo boxes",
                vec![
                    control("Regular", regular.clone()),
                    control("Disabled", disabled.clone()),
                    control("Error", error.clone()),
                    control("Editable", editable.clone()),
                    control("Editable, disabled", editable_disabled.clone()),
                ],
            ),
            section(
                "Items",
                vec![
                    control("Icons", icons[0].clone()),
                    control("Secondary text", secondary[0].clone()),
                    control("Text at the end", ends[0].clone()),
                    control("No room for it", narrow.clone()),
                    control("Groups", grouped[0].clone()),
                    // With room for what is typed over it.
                    focusable("With a speed search", {
                        let combo = div().absolute().left(px(20.)).top(px(50.)).child(searched.clone());
                        div().relative().w(px(300.)).h(px(84.)).child(combo)
                    })
                    .typed("t"),
                ],
            ),
            section(
                "Their lists",
                vec![
                    opens("Of a combo box", with_list[0].clone()),
                    opens("A list popup", with_list[1].clone()),
                    opens("With icons", icons[1].clone()),
                    opens("With secondary text", secondary[1].clone()),
                    opens("With text at the end", ends[1].clone()),
                    opens("In groups", grouped[1].clone()),
                ],
            ),
            section(
                "Items to edit",
                vec![
                    control("Another item", vendors[0].clone()),
                    control("A new one", vendors[1].clone()),
                    control("Its own text", vendors[2].clone()),
                    opens("List", vendors[3].clone()),
                ],
            )
            .note("The second item asks for a text, and the last one can be changed. The box is editable while one of them is chosen."),
            section(
                "A field that can't be edited",
                vec![control("Regular", fixed[0].clone()), control("Disabled", fixed[1].clone()), opens_at_end("List", fixed[2].clone())],
            )
            .note("Its icon and the button are in the field, and the arrow opens the list."),
            section(
                "Labels with an arrow",
                vec![
                    still("Regular", label("public", true)),
                    still("Disabled", label("public", false)),
                    still("Cut off", label("A name that is too long for it", true)),
                ],
            )
            .note("What a table's cell shows that opens a list."),
            section(
                "Combo box buttons",
                vec![
                    control("With an icon", ComboBoxButton::new("severity", warning(), "Warning", open)),
                    control("Text only", ComboBoxButton::new("plain", None, "Warning", open)),
                    control("Disabled", ComboBoxButton::new("severity-disabled", warning(), "Warning", open).enabled(false)),
                ],
            ),
        ]
    })
}

/// The rating part of a feedback dialog, and the button that asks for what is missing.
struct Feedback(Entity<RatingBlock>);

impl Render for Feedback {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        const TEXT: &str = "Send Feedback";
        let mut rows = self.0.read(cx).rows(window, cx);
        let block = self.0.clone();
        let send = Button::new("send", TEXT).on_click(move |_, window, cx| {
            if let Some(stars) = block.update(cx, |block, cx| block.apply(window, cx)) {
                say(format!("{stars} stars"), cx);
            }
        });
        let width = Button::width(TEXT, window, cx);
        rows.push(Row::new(vec![Cell::button(send, TEXT, width)]));
        jolt_ui::form_layout::layout_dialog(rows, window, cx).0
    }
}

pub fn rating(window: &mut Window, cx: &mut App) -> Content {
    let fields = [("None yet", 0), ("Three stars", 3), ("All", 5)].map(|(name, stars)| {
        let field = cx.new(|cx| {
            let mut field = RatingField::new(window, cx);
            field.set_rating(stars, cx);
            field
        });
        (name, field)
    });
    let label = "How satisfied are you with the search?";
    let hint = "Think of the last week. It is fine to answer for a single project, or for the one that you work on most.";
    let mut block = |change: &dyn Fn(RatingBlock) -> RatingBlock| {
        let block = cx.new(|cx| change(RatingBlock::new(label, window, cx)));
        cx.new(|_| Feedback(block))
    };
    let parts = [
        ("Required", block(&|block| block.required("Choose a rating"))),
        ("Required, with a hint", block(&|block| block.with_hint(hint).required("Choose a rating"))),
        ("Not required", block(&|block| block.with_hint(hint))),
    ];
    Content::new(move |_, _| {
        let fields = fields.iter().map(|(name, field)| focusable(*name, field.clone())).collect();
        vec![
            section("Rating", fields).note(
                "A click gives as many stars as it is on. The arrows, Tab and the digits go from star to star, and Enter gives them.",
            ),
            section("In a feedback dialog", parts.iter().map(|(name, part)| still(*name, part.clone())).collect())
                .note("Without a required rating the button shows what is missing until it is given."),
        ]
    })
}

pub fn slider(_: &mut Window, cx: &mut App) -> Content {
    let mut make = |vertical: bool, value: i32, change: &dyn Fn(Slider) -> Slider| {
        cx.new(|cx| {
            let slider = change(Slider::new(0, 100, value, cx));
            if vertical { slider.vertical() } else { slider }
        })
    };
    let ticks = |slider: Slider| slider.with_ticks(5, 25);
    let both = |slider: Slider| slider.with_ticks(5, 25).with_numbers();
    let mut kinds = |vertical: bool| {
        [
            ("Plain", make(vertical, 60, &|slider| slider), true),
            ("Ticks and labels", make(vertical, 60, &both), true),
            ("Ticks", make(vertical, 60, &ticks), true),
            ("At the start", make(vertical, 0, &|slider| slider), true),
            ("At the end", make(vertical, 100, &both), true),
            ("Disabled", make(vertical, 60, &|slider| slider), false),
            ("Disabled with ticks", make(vertical, 60, &both), false),
        ]
    };
    let (horizontal, vertical) = (kinds(false), kinds(true));
    let choices = [false, true].map(|vertical| {
        cx.new(|cx| {
            let slider = Slider::of_choices(["1", "2", "4", "8", "Disable"].map(SharedString::from).to_vec(), 1, cx);
            if vertical { slider.vertical() } else { slider }
        })
    });
    let turned = [
        ("Horizontal", false, false),
        ("Horizontal with ticks", false, true),
        ("Vertical", true, false),
        ("Vertical with ticks", true, true),
    ]
    .map(|(name, vertical, with_ticks)| {
        let slider = cx.new(|cx| {
            let slider = Slider::new(0, 100, 60, cx).inverted();
            let slider = if with_ticks { both(slider) } else { slider };
            if vertical { slider.vertical() } else { slider }
        });
        (name, slider)
    });
    for (_, slider, enabled) in horizontal.iter().chain(&vertical) {
        slider.update(cx, |slider, cx| slider.set_enabled(*enabled, cx));
    }
    Content::new(move |_, _| {
        let shown = |kinds: &[(&'static str, Entity<Slider>, bool)], choices: &Entity<Slider>| {
            let kinds = kinds.iter().map(|(name, slider, _)| focusable(*name, slider.clone()));
            kinds.chain([focusable("A few choices", choices.clone())]).collect()
        };
        let turned = turned.iter().map(|(name, slider)| focusable(*name, slider.clone())).collect();
        vec![
            section("Horizontal", shown(&horizontal, &choices[0])),
            section("Vertical", shown(&vertical, &choices[1])),
            section("The other way", turned).note("The least value is at the right or at the top."),
        ]
    })
}
