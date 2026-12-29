//! Tags that can be removed, alone and in rows.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use gpui::{App, AppContext as _, Bounds, FocusHandle, ParentElement as _, Pixels, SharedString, Styled as _, Window, div, px};
use jolt_ui::drop_down_link::DropDownLink;
use jolt_ui::form::Outline;
use jolt_ui::list_popup::{ListEntry, ListItem, ListStyle};
use jolt_ui::tag_button::{TagButton, tags_panel};
use jolt_ui::tag_row::{RowTag, TagRow, TagRowEvent};

use super::open_list;
use crate::gallery::{Content, say};
use crate::specimen::{Specimen, control, draggable, focusable, rested, section};

const VALUES: [&str; 3] = ["None", "Manifest", "File"];
const OPTIONS: [&str; 5] = ["VM options", "Allow multiple instances", "Working directory", "Environment", "Logs"];
const RUN: &str = "expui/run/run.svg";
/// What can be done before a launch, with its icon.
const STEPS: [(&str, Option<&str>); 4] =
    [("Run another configuration", None), ("Launch Web Browser", None), ("Unknown external tool", None), ("Build", Some(RUN))];

/// The tags that were removed. Starting the page over brings them back.
#[derive(Clone, Default)]
struct Gone(Rc<RefCell<HashSet<SharedString>>>);

impl Gone {
    fn tag(&self, id: &'static str, text: &'static str) -> TagButton {
        let (id, gone) = (SharedString::from(id), self.0.clone());
        TagButton::new(id.clone(), text, move |window, cx| {
            gone.borrow_mut().insert(id.clone());
            say(format!("Removed {text}"), cx);
            window.refresh();
        })
    }

    fn has(&self, id: &str) -> bool {
        self.0.borrow().contains(id)
    }

    fn shown(&self, id: &'static str, tag: TagButton) -> gpui::Div {
        div().flex().children((!self.has(id)).then_some(tag))
    }
}

/// Opens the list of values under the tag's link, and focuses the tag after a choice.
fn choose(bounds: &Bounds<Pixels>, value: &Rc<Cell<usize>>, focus: &FocusHandle, window: &mut Window, cx: &mut App) {
    let entries = VALUES.iter().map(|text| ListEntry::Item(ListItem::new(*text, *text))).collect();
    let (value, focus) = (value.clone(), focus.clone());
    let owner = window.window_handle();
    let chosen = move |id: SharedString, cx: &mut App| {
        value.set(VALUES.iter().position(|text| id == *text).unwrap_or_default());
        cx.defer(move |cx| {
            _ = owner.update(cx, |_, window, cx| {
                window.focus(&focus, cx);
                window.refresh();
            });
        });
    };
    open_list(None, entries, DropDownLink::popup_point(*bounds), ListStyle::default(), window, chosen, cx);
}

fn step(key: usize) -> RowTag {
    let (text, icon) = STEPS[key % STEPS.len()];
    RowTag { key, text: text.into(), icon: icon.map(Into::into) }
}

/// A row of steps, whose button adds the next one.
fn steps(count: usize, cx: &mut App) -> gpui::Entity<TagRow> {
    let row = cx.new(|cx| {
        let mut row = TagRow::new("Add task", cx);
        row.set_tooltip(Some("Double-click to edit settings".into()), cx);
        row.set_tags((0..count).map(step).collect(), cx);
        row
    });
    cx.subscribe(&row, |row, event, cx| match event {
        TagRowEvent::Add(_) => row.update(cx, |row, cx| {
            let key = row.tags().iter().map(|tag| tag.key + 1).max().unwrap_or_default();
            row.set_tags(row.tags().iter().cloned().chain([step(key)]).collect(), cx);
        }),
        TagRowEvent::Edit(key) => say(format!("Edit {}", step(*key).text), cx),
        TagRowEvent::Changed => {
            let texts: Vec<_> = row.read(cx).tags().iter().map(|tag| tag.text.to_string()).collect();
            say(format!("Now: {}", texts.join(", ")), cx);
        }
    })
    .detach();
    row
}

pub fn tags(_: &mut Window, cx: &mut App) -> Content {
    let gone = Gone::default();
    let (value, focus) = (Rc::new(Cell::new(1)), cx.focus_handle());
    let (some, front, none) = (steps(STEPS.len(), cx), steps(STEPS.len(), cx), steps(0, cx));
    Content::new(move |_, _| {
        let one = |name: &'static str, id: &'static str, text: &'static str| control(name, gone.shown(id, gone.tag(id, text)));
        // Over the cross.
        let crossed = |name: &'static str, id: &'static str, text: &'static str, x: f32| one(name, id, text).mouse_at(x, 18.);
        let outlined = |name: &'static str, id: &'static str, outline: Outline| -> Specimen {
            focusable(name, gone.shown(id, gone.tag(id, "VM options").outline(Some(outline))))
        };
        let build = gone.shown("build", gone.tag("build", "1. Build").icon(RUN));
        let (chosen, focused) = (value.clone(), focus.clone());
        let valued = gone.tag("valued", "Shorten command line").focus_handle(focus.clone());
        let valued = valued.choice(VALUES[value.get()], move |bounds, window, cx| choose(bounds, &chosen, &focused, window, cx));
        let panel = tags_panel().w(px(320.)).children(OPTIONS.iter().filter(|text| !gone.has(text)).map(|text| gone.tag(text, text)));
        vec![
            section(
                "Tags",
                vec![
                    crossed("A tag", "a-tag", "VM options", 97.),
                    crossed("Short", "short", "A", 71.),
                    crossed("Long", "long", "Allow multiple instances", 175.),
                    control("With an icon", build).mouse_at(91., 18.),
                    focusable("With a menu", gone.shown("valued", valued)).mouse_at(180., 17.),
                    rested("The cross's tooltip", gone.shown("tooltip", gone.tag("tooltip", "VM options"))).mouse_at(97., 18.),
                    outlined("Error", "error", Outline::Error),
                    outlined("Warning", "warning", Outline::Warning),
                ],
            )
            .note("The cross removes a tag, and Delete the one with the focus."),
            section("Several", vec![control("Row", panel).mouse_at(8., 120.)]),
            section(
                "In an order",
                vec![
                    draggable("Steps", div().w(px(480.)).child(some.clone())).mouse_at(60., 62.).then_mouse_at(245., 22.),
                    draggable("Steps, to the front", div().w(px(480.)).child(front.clone())).mouse_at(60., 62.).then_mouse_at(20., 22.),
                    control("Steps, none", div().w(px(480.)).child(none.clone())),
                ],
            )
            .note("Drag a step to another place, or double-click it."),
        ]
    })
}
