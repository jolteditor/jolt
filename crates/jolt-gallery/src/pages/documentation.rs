//! The popup with the problem and the documentation of what is under the mouse, and documentation in a pane.

use std::rc::Rc;

use gpui::{App, AppContext as _, Bounds, Context, Keystroke, ParentElement as _, Pixels, Styled as _, Subscription, Window, div, px};
use jolt_ui::documentation_pane::{self, Documentation, MarkdownText};
use jolt_ui::highlight_hover_popup::{self, Contents, Fix, Place, PopupEvent, ShownPopup};

use crate::gallery::{Content, say};
use crate::owner::{Owner, watch};
use crate::specimen::{opened, section, still};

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
            PopupEvent::LinkOpened => self.close(cx),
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
}

pub fn documentation(_: &mut Window, cx: &mut App) -> Content {
    let popups = cx.new(|_| Popups { shown: None, shows_fix: true, documents_on_hover: true });
    Content::new(move |_, cx| {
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
                "In a pane",
                vec![still("Markdown", div().p(px(8.)).bg(background).child(MarkdownText::new(markdown, 360., background)))],
            ),
        ]
    })
}

#[cfg(test)]
mod tests {
    use gpui::{IntoElement, TestAppContext};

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
