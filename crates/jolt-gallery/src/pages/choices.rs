//! What chooses from a few values.

use gpui::{App, AppContext as _, Bounds, Entity, ParentElement as _, Pixels, SharedString, Styled as _, Window, div, px};
use jolt_ui::checkbox::{CheckBox, RadioGroup};
use jolt_ui::combo_box::{ComboBox, ItemEnd};
use jolt_ui::combo_box_button::ComboBoxButton;
use jolt_ui::list_popup::{ListEntry, ListItem};
use jolt_ui::slider::Slider;
use jolt_ui::{ActiveTheme as _, current_theme, icon};

use super::{kept, open_list, say_choice, set};
use crate::gallery::Content;
use crate::specimen::{control, focusable, opens, section, still};

pub fn checkboxes(_: &mut Window, _: &mut App) -> Content {
    let (on, off, chosen) = (kept(true), kept(false), kept(0));
    let states = kept([Some(true), None, Some(false)]);
    let group = RadioGroup::default();
    Content::new(move |_, cx| {
        let info = current_theme::window::info_foreground(cx.theme());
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
        let radio = |index: usize, text: &'static str| {
            let chosen = chosen.clone();
            CheckBox::radio(("radio", index), text, chosen.get() == index)
                .in_group(&group)
                .on_toggle(move |_, window, _| set(&chosen, index, window))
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
                "Radio buttons",
                vec![
                    control("Selected", radio(0, "In the project")),
                    control("Not selected", radio(1, "In a folder")),
                    control("Selected, disabled", CheckBox::radio("radio-disabled", "In a scope", true).enabled(false)),
                    control("Not selected, disabled", CheckBox::radio("radio-off-disabled", "In a scope", false).enabled(false)),
                ],
            )
            .note("Tab reaches the selected one of a group, and the arrow keys select another."),
        ]
    })
}

pub fn combo_boxes(_: &mut Window, cx: &mut App) -> Content {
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
    let ends = twice(&|combo, cx| {
        combo.set_list_popup();
        combo.set_ends(["1.92", "6.0", "3.14", "1.26"].map(|text| ItemEnd { icon: None, text: text.into() }).to_vec(), cx);
    });
    let grouped = twice(&|combo, _| {
        combo.set_list_popup();
        combo.set_separators(vec![(2, "Interpreted and others".into())]);
    });
    let editable = cx.new(|cx| ComboBox::editable(names(), "Rust 2024", cx));
    let editable_disabled = cx.new(|cx| {
        let mut combo = ComboBox::editable(names(), "Rust 2024", cx);
        combo.set_enabled(false, cx);
        combo
    });
    let open = |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
        let entries = ["Error", "Warning", "Weak warning"].map(|text| ListEntry::Item(ListItem::new(text, text)));
        let origin = ComboBoxButton::popup_point(bounds, cx);
        open_list(None, entries.into(), origin, Default::default(), window, say_choice, cx);
    };
    Content::new(move |_, _| {
        let warning = || Some(icon("expui/status/warning.svg"));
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
                    control("Groups", grouped[0].clone()),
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

pub fn slider(_: &mut Window, cx: &mut App) -> Content {
    let labels = || ["Off", "Low", "Medium", "High"].map(SharedString::from).to_vec();
    let regular = cx.new(|cx| Slider::new(labels(), 1, cx));
    let disabled = cx.new(|cx| {
        let mut slider = Slider::new(labels(), 2, cx);
        slider.set_enabled(false, cx);
        slider
    });
    Content::new(move |_, cx| {
        let room = |slider: &Entity<Slider>| div().w(px(jolt_ui::slider::WIDTH)).h(px(Slider::height(cx))).child(slider.clone());
        vec![section("Sliders", vec![focusable("Regular", room(&regular)), focusable("Disabled", room(&disabled))])]
    })
}
