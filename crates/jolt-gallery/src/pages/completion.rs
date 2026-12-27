//! The completion popup, with something that does the editor's part: the popup only tells what is clicked, and the keys
//! stay with its owner.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, InteractiveElement as _, IntoElement, Keystroke, ParentElement as _, Pixels, Render,
    Styled as _, Subscription, Window, canvas, div, px,
};
use jolt_ui::ActiveTheme as _;
use jolt_ui::button::Button;
use jolt_ui::documentation_pane::Documentation;
use jolt_ui::lookup_popup::{Anchor, Lookup, LookupContents, LookupEvent, LookupItem};

use crate::gallery::{Content, say};
use crate::owner::{Owner, watch};
use crate::specimen::{opens, section};

/// The popup while it shows, and what closes it or gives it keys.
struct Shown {
    lookup: Lookup,
    anchor: Anchor,
    _subscriptions: [Subscription; 3],
}

struct Suggestions {
    contents: LookupContents,
    shown: Option<Shown>,
}

impl Suggestions {
    fn new() -> Self {
        let item = |text: &'static str, tail: &'static str, kind: &'static str, icon: &str| LookupItem {
            text: text.into(),
            matched: vec![0..2],
            tail: tail.into(),
            type_text: kind.into(),
            icon: Some(format!("expui/nodes/{icon}.svg").into()),
            ..Default::default()
        };
        let items = vec![
            LookupItem { bold: true, ..item("render", "(&mut self, window, cx)", "impl IntoElement", "method") },
            item("rev", "()", "Rev<Self>", "method"),
            item("reduce", "(f)", "Option<Self::Item>", "method"),
            LookupItem { strikeout: true, ..item("rename_ids", "(renamed)", "()", "method") },
            item("reference", "", "Vec<Function>", "field"),
        ];
        Self { contents: LookupContents { items: Rc::new(items), focused: true, ..Default::default() }, shown: None }
    }

    fn open(&mut self, at: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let (this, owner) = (cx.weak_entity(), window.window_handle());
        let on_event = Rc::new(move |event, cx: &mut App| {
            let this = this.clone();
            // The popup is busy with the click.
            cx.defer(move |cx| drop(owner.update(cx, |_, window, cx| this.update(cx, |this, cx| this.answer(event, window, cx)))));
        });
        let theme = cx.theme();
        let (font, size) = (theme.editor_font(), theme.editor_font_size);
        let anchor = Anchor { at: at.bottom_left(), line_height: px(22.) };
        self.contents.selected = 0;
        let lookup = Lookup::open(self.contents.clone(), anchor, font, size, on_event, window, cx);
        self.shown = Some(Shown { lookup, anchor, _subscriptions: watch(window, cx) });
    }

    fn select(&mut self, item: usize, window: &Window, cx: &mut Context<Self>) {
        self.contents.selected = item;
        let Some(shown) = &self.shown else { return };
        shown.lookup.select(item, cx);
        if shown.lookup.shows_documentation() {
            self.document(window, cx);
        }
    }

    fn choose(&mut self, item: usize, cx: &mut Context<Self>) {
        self.close(cx);
        say(format!("Chose {}", self.contents.items[item].text), cx);
    }

    fn document(&self, window: &Window, cx: &mut Context<Self>) {
        let (Some(shown), item) = (&self.shown, &self.contents.items[self.contents.selected]) else { return };
        let documentation = Documentation {
            path: None,
            definition: Some(format!("{}{}: {}", item.text, item.tail, item.type_text)),
            language: None,
            description: format!("What there is to say about {}.", item.text),
            markdown: false,
            ..Documentation::default()
        };
        shown.lookup.show_documentation(Some((&documentation, |_, _, _| Vec::new())), window, cx);
    }

    /// Shows the contents after a change, with the item that was selected.
    fn update(&self, window: &Window, cx: &mut Context<Self>) {
        if let Some(shown) = &self.shown {
            shown.lookup.update(self.contents.clone(), false, shown.anchor, window, cx);
        }
    }

    fn answer(&mut self, event: LookupEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            LookupEvent::Selected(item) => self.select(item, window, cx),
            LookupEvent::Chosen(item) => self.choose(item, cx),
            LookupEvent::SortByName(by_name) => {
                let selected = self.contents.items[self.contents.selected].clone();
                let mut items = if by_name { self.contents.items.to_vec() } else { Self::new().contents.items.to_vec() };
                if by_name {
                    items.sort_by(|a, b| a.text.cmp(&b.text));
                }
                self.contents.selected = items.iter().position(|item| *item == selected).unwrap_or(0);
                (self.contents.items, self.contents.by_name) = (Rc::new(items), by_name);
                self.update(window, cx);
            }
            LookupEvent::Document => self.document(window, cx),
            LookupEvent::DocumentsByItself(shows) => self.contents.documents = shows,
            LookupEvent::DocumentsOnHover(shows) => self.contents.documents_on_hover = shows,
            LookupEvent::DocumentationClosed => self.shown.iter().for_each(|shown| shown.lookup.show_documentation(None, window, cx)),
            LookupEvent::Settings => {
                self.close(cx);
                say("Asked for the settings of the completion", cx);
            }
            LookupEvent::Resized(limits) => self.contents.limits = limits,
            // No item has actions.
            LookupEvent::Action(..) | LookupEvent::ShowsBulb(_) => {}
        }
    }
}

impl Owner for Suggestions {
    /// The keys that an editor passes on (`LookupActionHandler`); whether it was one.
    fn key(&mut self, key: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(shown) = &self.shown else { return false };
        if shown.lookup.key(key, cx) {
            return true;
        }
        if key.modifiers.modified() {
            return false;
        }
        let (selected, count, page) = (self.contents.selected, self.contents.items.len(), shown.lookup.page(cx));
        // `ScrollingUtil`: up and down go round, pages don't.
        match key.key.as_str() {
            "up" => self.select((selected + count - 1) % count, window, cx),
            "down" => self.select((selected + 1) % count, window, cx),
            "pageup" => self.select(selected.saturating_sub(page - 1), window, cx),
            "pagedown" => self.select((selected + page - 1).min(count - 1), window, cx),
            "enter" | "tab" => self.choose(selected, cx),
            "escape" => self.close(cx),
            _ => return false,
        }
        true
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(shown) = self.shown.take() {
            shown.lookup.close(cx);
        }
    }

    fn has_focus(&self, cx: &mut App) -> bool {
        self.shown.as_ref().is_some_and(|shown| shown.lookup.documentation_has_focus(cx))
    }
}

impl Render for Suggestions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let place = Rc::new(Cell::new(Bounds::default()));
        let record = place.clone();
        let this = cx.weak_entity();
        let button = Button::new("open completion", "Show").on_click(move |_, window, cx| {
            this.update(cx, |this, cx| if this.shown.is_some() { this.close(cx) } else { this.open(place.get(), window, cx) }).ok();
        });
        div()
            .relative()
            .child(button)
            .child(canvas(move |bounds, _, _| record.set(bounds), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
            // As a press in the editor does.
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close(cx)))
    }
}

pub fn completion(_: &mut Window, cx: &mut App) -> Content {
    let suggestions: Entity<Suggestions> = cx.new(|_| Suggestions::new());
    Content::new(move |_, _| {
        vec![
            section("Suggestions", vec![opens("List", suggestions.clone())]).note(
                "A click selects, a double click chooses. The page takes the keys, as an editor does: arrows, Enter, Tab and Escape.",
            ),
        ]
    })
}

#[cfg(test)]
mod tests {
    use gpui::{MouseButton, MouseDownEvent, MouseUpEvent, TestAppContext, VisualTestContext, point};

    use super::*;

    fn selected(suggestions: &Entity<Suggestions>, cx: &mut VisualTestContext) -> Option<usize> {
        suggestions.read_with(cx, |this, _| this.shown.as_ref().map(|_| this.contents.selected))
    }

    /// Clicks the popup's row, which is in a window of its own.
    fn click(row: usize, click_count: usize, cx: &mut VisualTestContext) {
        let own = cx.update(|window, _| window.window_handle());
        let popup = cx.windows().into_iter().find(|window| *window != own).expect("the popup's window");
        let mut popup = VisualTestContext::from_window(popup, cx);
        // The rows are as tall as `List.rowHeight`, under an inset of 4.
        let position = point(px(60.), px(4. + 24. * row as f32 + 12.));
        popup.simulate_event(MouseDownEvent { position, click_count, button: MouseButton::Left, ..Default::default() });
        popup.simulate_event(MouseUpEvent { position, click_count, button: MouseButton::Left, ..Default::default() });
    }

    #[gpui::test]
    fn the_page_answers_clicks_and_keys(cx: &mut TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let (suggestions, mut cx) = cx.add_window_view(|_, _| Suggestions::new());
        let cx = &mut cx;
        let open = |cx: &mut VisualTestContext| {
            suggestions.update_in(cx, |this, window, cx| this.open(Bounds::default(), window, cx));
            cx.run_until_parked_with_frame();
        };
        open(cx);
        for (key, expected) in [("up", 4), ("down", 0), ("down", 1), ("pagedown", 4), ("pageup", 0)] {
            cx.simulate_keystrokes(key);
            assert_eq!(selected(&suggestions, cx), Some(expected), "after {key}");
        }
        for row in [3, 2] {
            click(row, 1, cx);
            assert_eq!(selected(&suggestions, cx), Some(row));
        }
        assert_eq!(selected(&suggestions, cx), Some(2));
        suggestions.update_in(cx, |this, window, cx| this.answer(LookupEvent::SortByName(true), window, cx));
        assert_eq!(selected(&suggestions, cx), Some(0), "reduce is the first by name");
        cx.simulate_keystrokes("escape");
        assert_eq!(selected(&suggestions, cx), None);
        open(cx);
        cx.simulate_keystrokes("enter");
        assert_eq!(selected(&suggestions, cx), None);
        open(cx);
        click(1, 2, cx);
        assert_eq!(selected(&suggestions, cx), None);
    }
}
