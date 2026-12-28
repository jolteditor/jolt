//! The popup with the problem and the documentation of what is under the mouse, and documentation in a pane.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, FocusHandle, IntoElement, Keystroke, ParentElement as _, Pixels, Render, Styled as _,
    Subscription, Window, div, px,
};
use jolt_ui::documentation_font_size::DocumentationFontSize;
use jolt_ui::documentation_pane::{
    self, Detail, Documentation, DocumentationPane, EditSource, HtmlPane, Location, MarkdownText, OpenLink, PaneState, PlacedPane,
};
use jolt_ui::highlight_hover_popup::{self, Contents, Fix, Place, PopupEvent, ShownPopup};

use crate::gallery::{Content, say};
use crate::owner::{Owner, watch};
use crate::specimen::{draggable, opened, section, still};

const FIX: &str = "Remove unused import";

fn documented() -> Documentation {
    Documentation {
        path: Some("jolt_ui::button".into()),
        definition: Some("pub fn default_button(mut self, default: bool) -> Self".into()),
        language: Some("rust".into()),
        description:
            "Makes it the **default** button, which is filled.\n\n- `Enter` presses it in a dialog.\n- There is one in a dialog.\n\n\
                      See [the guidelines](https://jolteditor.com)."
                .into(),
        markdown: true,
        ..Documentation::default()
    }
}

/// Documentation with links of all kinds.
const LINKS: &str = "Fills [a button](https://jolteditor.com/a) and says so in [a text that goes on in the line after the one that it \
                     starts in](https://jolteditor.com/b).\n\n- [`Enter` presses it](https://jolteditor.com/c) in a dialog.\n- There is one.\n\n\
                     | Key | What it does |\n| --- | --- |\n| `Space` | [Presses it](https://jolteditor.com/d) |\n\n\
                     ```\nlet button = Button::new();\n```\nThe end.";

/// What is known of a file, and where it is.
fn of_a_file(place: &str, cx: &App) -> Documentation {
    let detail = |label: &str, value: &str| Detail { label: label.into(), value: value.into(), color: None };
    let theme = jolt_ui::ActiveTheme::theme(cx);
    Documentation {
        definition: Some("/home/user/projects/sample/src/pages/documentation.rs".into()),
        details: vec![
            Detail { color: Some(theme.color_or("Link.activeForeground", 0x548AF7)), ..detail("VCS Status:", "Modified") },
            detail("Size:", "12.4 kB"),
            detail("Type:", "Rust"),
        ],
        location: Some(Location { icon: "expui/nodes/module.svg".into(), text: place.to_owned().into() }),
        ..Documentation::default()
    }
}

/// Documentation that can have the focus, as in its popup.
struct Focused {
    pane: PlacedPane,
    state: PaneState,
    focus: FocusHandle,
    _keys: Subscription,
}

impl Focused {
    /// After so many presses of Tab.
    fn with_links(tabs: usize, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let documentation = Documentation {
            definition: Some("pub fn default_button(mut self, default: bool) -> Self".into()),
            language: Some("rust".into()),
            description: LINKS.into(),
            markdown: true,
            ..Documentation::default()
        };
        Self::new(&documentation, None, tabs, window, cx)
    }

    fn new(documentation: &Documentation, source: Option<EditSource>, tabs: usize, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let pane = DocumentationPane::new(documentation, documentation_pane::background(cx), &|_, _| Vec::new(), window, cx);
        let pane = pane.place(400., window, cx);
        let (this, focus) = (cx.weak_entity(), cx.focus_handle());
        let state = PaneState::new(cx).focused_by(focus.clone()).with_source(source);
        for _ in 0..tabs {
            pane.key(&state, &Keystroke::parse("tab").expect("a key"), &Self::open(), window, cx);
        }
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            this.update(cx, |this, cx| {
                if this.focus.is_focused(window) && this.pane.key(&this.state, &event.keystroke, &Self::open(), window, cx) {
                    cx.stop_propagation();
                    cx.notify();
                }
            })
            .ok();
        });
        Self { pane, state, focus, _keys: keys }
    }

    fn open() -> OpenLink {
        Rc::new(|link, _, cx| say(format!("Followed {link}"), cx))
    }
}

impl Render for Focused {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let menu: documentation_pane::OpenMenu = Rc::new(|_, _, cx| say("Asked for its menu", cx));
        self.pane.render(&self.state, &Self::open(), Some(&menu), window, cx)
    }
}

/// What a popup shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Shows {
    problem: bool,
    documentation: bool,
}

struct Shown {
    popup: ShownPopup,
    shows: Shows,
    at: Bounds<Pixels>,
    _subscriptions: [Subscription; 3],
}

struct Popups {
    shown: Option<Shown>,
    /// The choices in the popups' menus.
    shows_fix: bool,
    documents_on_hover: bool,
}

impl Popups {
    fn show(&mut self, shows: Shows, at: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.close(cx);
        let (documentation, fix) = (documented(), Fix::Found(FIX.into()));
        let contents = Contents {
            message: shows.problem.then_some("unused import: <code>gpui::div</code>"),
            fix: shows.problem.then_some(&fix),
            shows_fix: self.shows_fix,
            documentation: shows.documentation.then_some((&documentation, |_, _, _| Vec::new())),
            documents_on_hover: self.documents_on_hover,
        };
        let place = Place::Under { at: at.bottom_left(), line_height: px(22.) };
        let (this, owner) = (cx.weak_entity(), window.window_handle());
        let on_event = Rc::new(move |event, cx: &mut App| {
            let this = this.clone();
            // The popup is busy with the click.
            cx.defer(move |cx| drop(owner.update(cx, |_, window, cx| this.update(cx, |this, cx| this.answer(event, window, cx)))));
        });
        let popup = highlight_hover_popup::show(&contents, place, on_event, window, cx);
        self.shown = Some(Shown { popup, shows, at, _subscriptions: watch(window, cx) });
    }

    fn answer(&mut self, event: PopupEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            // In an editor the popup stays from then on when the mouse leaves.
            PopupEvent::Pressed => {}
            PopupEvent::LinkOpened | PopupEvent::Closed => self.close(cx),
            PopupEvent::RunFix => {
                self.close(cx);
                say(format!("Chose {FIX}"), cx);
            }
            PopupEvent::ShowActions => {
                self.close(cx);
                say("Asked for all actions", cx);
            }
            PopupEvent::ShowFixes(shown) => {
                self.shows_fix = shown;
                if let Some((shows, at)) = self.shown.as_ref().map(|shown| (shown.shows, shown.at)) {
                    self.show(shows, at, window, cx);
                }
            }
            PopupEvent::ShowOnHover(shown) => self.documents_on_hover = shown,
        }
    }
}

impl Owner for Popups {
    /// Any key closes it, but those for its menu.
    fn key(&mut self, key: &Keystroke, _: &mut Window, cx: &mut Context<Self>) -> bool {
        let taken = self.shown.as_ref().is_some_and(|shown| shown.popup.key(key, cx));
        if !taken {
            self.close(cx);
        }
        taken
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(shown) = self.shown.take() {
            shown.popup.close(cx);
        }
    }

    fn has_focus(&self, cx: &mut App) -> bool {
        self.shown.as_ref().is_some_and(|shown| shown.popup.has_focus(cx))
    }
}

pub fn documentation(window: &mut Window, cx: &mut App) -> Content {
    let mut focused = |tabs| cx.new(|cx| Focused::with_links(tabs, window, cx));
    let panes: Vec<Entity<Focused>> = [0, 1, 2, 3, 4].map(&mut focused).into();
    let sizes = [("The smallest", "XX_SMALL"), ("Large", "X_LARGE"), ("The largest", "XX_LARGE")].map(|(name, size)| {
        // All documentation has the same one: it is put back.
        let kept = DocumentationFontSize::get(cx);
        DocumentationFontSize::named(size).unwrap_or_default().set(cx);
        let pane = cx.new(|cx| Focused::with_links(0, window, cx));
        kept.set(cx);
        (name, pane)
    });
    let places = [("A file", "sample"), ("In a place with a long name", "a project whose name is much too long to be all of it in here")];
    let files = places.map(|(name, place)| {
        let source: EditSource = Rc::new(|_, cx| say("Went to the source", cx));
        let documentation = of_a_file(place, cx);
        (name, cx.new(|cx| Focused::new(&documentation, Some(source), 0, window, cx)))
    });
    let popups = cx.new(|_| Popups { shown: None, shows_fix: true, documents_on_hover: true });
    Content::new(move |_, cx| {
        let html = |enabled| {
            let text = "Difference between <b><code>main</code></b> and <b><code>topic</code></b>:\u{2003}<a href=\"\">Swap branches</a>";
            div().w(px(220.)).child(HtmlPane::new(text, |_, _, cx| say("Clicked the link", cx)).enabled(enabled))
        };
        let popup = |name: &'static str, problem: bool, documentation: bool| {
            let shows = Shows { problem, documentation };
            let (opener, closer) = (popups.clone(), popups.clone());
            opened(name, move |bounds, window, cx| {
                opener.update(cx, |this, cx| {
                    let is_shown = this.shown.as_ref().is_some_and(|shown| shown.shows == shows);
                    if is_shown { this.close(cx) } else { this.show(shows, bounds, window, cx) }
                });
            })
            // A press on its own button is that one's to answer.
            .on_press_elsewhere(move |cx| {
                closer.update(cx, |this, cx| {
                    if this.shown.as_ref().is_some_and(|shown| shown.shows == shows) {
                        this.close(cx);
                    }
                });
            })
        };
        let markdown = "### A heading\nText with `code`, **bold** and *italic*, and a [link](https://jolteditor.com).\n\n1. One\n2. Two\n\n\
                        > A quote\n\n```\nlet code = true;\n```";
        let background = documentation_pane::background(cx);
        vec![
            section(
                "Over the editor",
                vec![popup("Problem", true, false), popup("Documentation", false, true), popup("Problem and documentation", true, true)],
            )
            .note("As in an editor, a press elsewhere or any key closes it."),
            section(
                "With the focus",
                vec![
                    draggable("Text to select", panes[0].clone())
                        .focused_by(panes[0].read(cx).focus.clone())
                        .mouse_at(60., 70.)
                        .then_mouse_at(120., 330.),
                    still("The first link", panes[1].clone()),
                    still("A link over two lines", panes[2].clone()),
                    still("Code in a link", panes[3].clone()),
                    still("In a table", panes[4].clone()),
                ],
            )
            .note(
                "As in its popup: Tab goes to the next link, Shift+Tab to the one before, Enter opens it. The arrows and pages scroll. \
                 Its text can be selected and copied.",
            ),
            section("Of what has a source", files.iter().map(|(name, pane)| still(*name, pane.clone())).collect())
                .note("The pencil goes there, as does the entry in the menu of a right click. A name that is cut has a tooltip."),
            section("At other font sizes", sizes.iter().map(|(name, pane)| still(*name, pane.clone())).collect())
                .note("\"Adjust Font Size…\" in the menu of the popup over the editor changes it, for all documentation."),
            section(
                "In a pane",
                vec![
                    still("Markdown", div().p(px(8.)).bg(background).child(MarkdownText::new(markdown, 360., background))),
                    still("Text with a link", html(true)),
                    still("Disabled", html(false)),
                ],
            ),
        ]
    })
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    impl gpui::Render for Popups {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[gpui::test]
    fn keys_and_events_close_the_popup(cx: &mut TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let (popups, mut cx) = cx.add_window_view(|_, _| Popups { shown: None, shows_fix: true, documents_on_hover: true });
        let cx = &mut cx;
        let shows = Shows { problem: true, documentation: true };
        for close in ["escape", "a", "a fix", "a link"] {
            popups.update_in(cx, |this, window, cx| this.show(shows, Bounds::default(), window, cx));
            cx.run_until_parked_with_frame();
            assert_eq!(cx.windows().len(), 2, "before {close}");
            match close {
                "a fix" => popups.update_in(cx, |this, window, cx| this.answer(PopupEvent::RunFix, window, cx)),
                "a link" => popups.update_in(cx, |this, window, cx| this.answer(PopupEvent::LinkOpened, window, cx)),
                key => cx.simulate_keystrokes(key),
            }
            cx.run_until_parked_with_frame();
            assert_eq!(cx.windows().len(), 1, "after {close}");
        }
        popups.update_in(cx, |this, window, cx| this.show(shows, Bounds::default(), window, cx));
        popups.update_in(cx, |this, window, cx| this.answer(PopupEvent::ShowFixes(false), window, cx));
        cx.run_until_parked_with_frame();
        assert_eq!((cx.windows().len(), popups.read_with(cx, |this, _| this.shows_fix)), (2, false));
    }
}
