//! Got It tooltips, over the page.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{App, AppContext as _, IntoElement as _, ParentElement as _, Styled as _, Window, div, point, px, rgb};
use jolt_ui::balloon::Position;
use jolt_ui::got_it_tooltip::{DEFAULT_TIMEOUT, GotItText, GotItTooltip, GotItTooltips};
use jolt_ui::keymap_text::text_keys;

use crate::gallery::{Content, say};
use crate::specimen::{Anchor, Specimen, opened_beside, section};

const DRAG: &str = "Drag a tool window's button to move it to another side.";
const PUT_ASIDE: &str = "The changes are kept until they are committed. Untracked files are kept as well, unless they are ignored. Everything \
                         that was put aside can be brought back later from the list, also on another branch, where it may conflict with what \
                         changed there since.";
const URL: &str = "https://example.com";
const INFORMATION: &str = "expui/status/info.svg";
const ADD: &str = "expui/general/add.svg";

/// Something to show above a text.
fn picture(_: &mut Window, _: &mut App) -> gpui::AnyElement {
    let square = div().absolute().left(px(20.)).top(px(20.)).size(px(80.)).bg(rgb(0xFFD21F));
    div().relative().size_full().bg(rgb(0x3574F0)).child(square).into_any_element()
}

pub fn got_it(window: &mut Window, cx: &mut App) -> Content {
    let tooltips = cx.new(|cx| GotItTooltips::new(window, cx));
    let shown = tooltips.clone();
    let anchors: RefCell<HashMap<&'static str, Anchor>> = RefCell::default();
    let last: Rc<RefCell<Option<&'static str>>> = Rc::default();
    Content::new(move |_, _| {
        let tooltip = |name: &'static str, side: Position, look: &dyn Fn(GotItTooltip) -> GotItTooltip, text: GotItText| -> Specimen {
            let anchor = anchors.borrow_mut().entry(name).or_default().clone();
            let tooltip = look(GotItTooltip::new(name, text)).position(side).on_seen(move |_, cx| say(format!("Saw {name}"), cx));
            let (host, last, place) = (shown.clone(), last.clone(), anchor.clone());
            opened_beside(name, anchor, move |window, cx| {
                let place = place.clone();
                let target = Rc::new(move |_: &Window, _: &App| {
                    let bounds = place.bounds();
                    let (center, middle) = (bounds.center().x, bounds.center().y);
                    let at = match side {
                        Position::Below => point(center, bounds.bottom()),
                        Position::Above => point(center, bounds.top()),
                        Position::AtLeft => point(bounds.left(), middle),
                        Position::AtRight => point(bounds.right(), middle),
                    };
                    // The point is just outside of the button, which has to show.
                    place.shows(bounds.center()).then_some(at)
                });
                let (tooltip, before) = (tooltip.clone(), last.replace(Some(name)));
                host.update(cx, |host, cx| {
                    // Else it would wait until the other was closed.
                    if let Some(before) = before.filter(|before| *before != name) {
                        host.hide(before, window, cx);
                    }
                    host.show(tooltip, target, cx);
                });
            })
        };
        let below =
            |name: &'static str, look: &dyn Fn(GotItTooltip) -> GotItTooltip, text: GotItText| tooltip(name, Position::Below, look, text);
        let titled = |tooltip: GotItTooltip| tooltip.header("Move tool windows");
        let contrast = |name: &'static str, look: &dyn Fn(GotItTooltip) -> GotItTooltip, text: GotItText| {
            below(name, &|it| look(it).contrast_colors(), text)
        };
        let skip = |tooltip: GotItTooltip| tooltip.secondary_button("Skip all", |_, cx| say("Pressed Skip all", cx));
        let plain = |name: &'static str, text: GotItText| below(name, &|tooltip| tooltip, text);
        let in_text = |text: &'static str| move |_: &mut Window, cx: &mut App| say(format!("Pressed {text}"), cx);
        let palette = text_keys(&[(false, false, true, true, "a")]);
        let escape = text_keys(&[(false, false, false, false, "escape")]);
        let find = GotItText::new("Press ").keys(palette).text(" to find an action by its name, or ").keys(escape);
        vec![
            section(
                "Texts",
                vec![
                    plain("Text", DRAG.into()),
                    below("Header", &titled, DRAG.into()),
                    below("Long", &|it| it.header("Put changes aside"), PUT_ASIDE.into()),
                    below("Link", &|it| titled(it).link("Open settings", |_, cx| say("Pressed Open settings", cx)), DRAG.into())
                        .then_mouse_at(60., 118.),
                    below("Browser link", &|it| titled(it).browser_link("Learn more", URL), DRAG.into()),
                    below("Secondary button", &|it| skip(titled(it)), DRAG.into()).then_mouse_at(140., 132.),
                    below("Contrast button", &|it| titled(it).contrast_button().button_label("Next"), DRAG.into()),
                    below("Goes by itself", &|it| titled(it).timeout(DEFAULT_TIMEOUT), DRAG.into()),
                    below("Narrow", &|it| titled(it).max_width(160.), DRAG.into()),
                ],
            ),
            section(
                "Beside the text",
                vec![
                    below("Icon", &|it| titled(it).icon(INFORMATION), DRAG.into()),
                    below("Icon without a header", &|it| it.icon(INFORMATION), DRAG.into()),
                    below("Step", &|it| skip(titled(it)).step(1).button_label("Next"), DRAG.into()),
                    below("Step without a header", &|it| it.step(12), DRAG.into()),
                ],
            ),
            section(
                "In the text",
                vec![
                    plain(
                        "Code",
                        GotItText::new("Add ")
                            .code("--release")
                            .text(" to build without checks, as ")
                            .code("cargo build")
                            .text(" does with it."),
                    ),
                    plain("Shortcut", find.clone().text(" to close the list.")),
                    plain(
                        "Link in the text",
                        GotItText::new("Files that are ").link("ignored", in_text("ignored")).text(" don't show here."),
                    )
                    .then_mouse_at(135., 64.),
                    plain("Browser link in the text", GotItText::new("Read ").browser_link("about commits", URL).text(" first.")),
                    plain("Icon in the text", GotItText::new("Press ").icon(ADD).text(" to add a file.")),
                    plain("Bold", "What is <b>staged</b> is committed.<br>The rest stays as it is.".into()),
                ],
            ),
            section(
                "Above the text",
                vec![
                    below("Picture", &|it| titled(it).picture((248., 120.), picture), DRAG.into()),
                    below(
                        "Picture without a border",
                        &|it| titled(it).picture((248., 120.), picture).without_picture_border(),
                        DRAG.into(),
                    ),
                    below("Picture and step", &|it| titled(it).step(1).picture((248., 120.), picture), DRAG.into()),
                ],
            ),
            section(
                "On a contrasting background",
                vec![
                    contrast(
                        "Contrast link",
                        &|it| titled(it).link("Open settings", |_, cx| say("Pressed Open settings", cx)),
                        DRAG.into(),
                    )
                    .then_mouse_at(60., 118.),
                    contrast("Contrast step", &|it| skip(titled(it)).step(1).button_label("Next"), DRAG.into()),
                    contrast("Contrast icon", &|it| titled(it).icon(INFORMATION), DRAG.into()),
                    contrast("Contrast picture", &|it| titled(it).picture((248., 120.), picture), DRAG.into()),
                    contrast("Contrast code", &|it| it, GotItText::new("Add ").code("--release").text(" to build without checks.")),
                    contrast("Contrast shortcut", &|it| it, find.clone().text(" to close the list.")),
                    contrast("Contrast browser link", &|it| it, GotItText::new("Read ").browser_link("about commits", URL).text(" first.")),
                ],
            ),
            section(
                "Sides",
                vec![
                    tooltip("Above", Position::Above, &|it| it, DRAG.into()),
                    tooltip("Below", Position::Below, &|it| it, DRAG.into()),
                    tooltip("At the right", Position::AtRight, &|it| it, DRAG.into()),
                    tooltip("At the left", Position::AtLeft, &|it| it, DRAG.into()),
                ],
            ),
            section("With the focus", vec![below("Buttons", &|it| skip(titled(it)).focused(), DRAG.into())]),
        ]
    })
    .over(tooltips)
}
