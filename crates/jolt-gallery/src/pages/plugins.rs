//! What a page of plugins has beside its texts.

use gpui::{App, SharedString, Window};
use jolt_ui::badge::BadgeColor;
use jolt_ui::button::{Button, OptionButton, OptionList};
use jolt_ui::count::Count;
use jolt_ui::list_popup::ListItem;
use jolt_ui::plugin_button::{Prominence, STATUS_WIDTH};
use jolt_ui::rating::Rating;
use jolt_ui::tag::{Tag, TagKind};

use super::{open_list, say_choice};
use crate::gallery::{Content, say};
use crate::specimen::{Specimen, control, focusable, opens_at_end, section, still};

/// A button whose list has the look of the plugin pages, and whose part left of the arrow is that wide.
fn with_list(button: OptionButton, main: f32, options: &'static [&'static str]) -> OptionButton {
    button.on_click(|_, _, cx| say("Pressed", cx)).on_arrow(move |arrow, window, cx| {
        let list: OptionList = OptionButton::install_list(cx);
        let (origin, style) = list.place(OptionButton::width_around_main(main, cx), arrow, cx);
        let entries = list.entries(options.iter().map(|text| ListItem::new(*text, *text)));
        open_list(None, entries, origin, style, window, say_choice, cx);
    })
}

fn tag(name: &'static str, kind: TagKind, cx: &App) -> Specimen {
    let tag = Tag::new(name, name).kind(kind).on_click(move |_, _, cx| say(format!("Searching for {name}"), cx));
    control(
        name,
        match Tag::usual_tooltip(kind, cx) {
            Some(tooltip) => tag.tooltip(tooltip),
            None => tag,
        },
    )
}

pub fn plugins(_: &mut Window, _: &mut App) -> Content {
    Content::new(|window, cx| {
        let pressed = |name: &'static str| move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| say(format!("Pressed {name}"), cx);
        let options: &[&str] = &["Install from Disk", "Remove"];
        let status = OptionButton::install_status("option-installed", "Installed");
        let natural = "Enable for All Projects";
        let natural_width = Button::width(natural, window, cx);
        let badge = |name: &'static str, color| {
            still(name, Tag::new(SharedString::from(format!("{name}-badge")), name).badge(color).on_click(pressed(name)))
        };
        vec![
            section(
                "Plugin buttons",
                vec![
                    focusable("Install", Button::install("install", Prominence::Outlined, cx).on_click(pressed("Install"))),
                    focusable("Install, filled", Button::install("filled", Prominence::Filled, cx).on_click(pressed("Install"))),
                    focusable("Install, plain", Button::install("plain", Prominence::Plain, cx).on_click(pressed("Install"))),
                    still("Installed", Button::install_status("installed", "Installed")),
                    still("Not for this version", Button::install("no", Prominence::Filled, cx).enabled(false)),
                    focusable("Update", Button::update("update", Prominence::Filled, cx).on_click(pressed("Update"))),
                    focusable("Update, plain", Button::update("update-plain", Prominence::Plain, cx).on_click(pressed("Update"))),
                    focusable("Restart", Button::restart("restart", "Restart IDE", Prominence::Filled, cx).on_click(pressed("Restart"))),
                ],
            )
            .note("As wide for one word as for another, so that they line up in a list."),
            section(
                "Option buttons of plugins",
                vec![
                    focusable("Install", with_list(OptionButton::install("option-install", cx), 72., options)),
                    focusable("As wide as a status", {
                        with_list(OptionButton::install("option-wide", cx).main_width(STATUS_WIDTH), STATUS_WIDTH, options)
                    }),
                    still("Installed", status),
                    focusable("Natural width", with_list(OptionButton::new("option-natural", natural), natural_width, &["Disable"])),
                    opens_at_end("Its options", with_list(OptionButton::install("option-open", cx), 72., options)),
                ],
            )
            .note("Their lists are close to them, without lines, and nothing is chosen at first."),
            section(
                "Tags",
                vec![
                    tag("Git", TagKind::Usual, cx),
                    tag("EAP", TagKind::Early, cx),
                    tag("Trial", TagKind::Trial, cx),
                    tag("Paid", TagKind::Paid, cx),
                    tag("Ultimate", TagKind::LargerEdition, cx),
                    control("Tiny", Tag::new("tiny", "Git").tiny().on_click(pressed("Git"))),
                ],
            )
            .note("Links to everything with the same tag."),
            section(
                "Tags as badges",
                vec![
                    badge("Git", BadgeColor::GraySecondary),
                    badge("Freemium", BadgeColor::GreenSecondary),
                    badge("Paid", BadgeColor::BlueSecondary),
                ],
            ),
            section(
                "Ratings",
                ["0", "1.1", "2.3", "3.5", "4.7", "4.9", "5.0"]
                    .map(|rating| still(rating, Rating::new(rating.parse().expect("a number"))))
                    .into(),
            ),
            section("Counts", [1, 2, 12, 123, 1234].map(|count: usize| still(count.to_string(), Count::new(count))).into()),
        ]
    })
}
