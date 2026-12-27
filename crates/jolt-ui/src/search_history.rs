// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/SearchTextField.java
// - platform/platform-impl/src/com/intellij/ide/ui/laf/darcula/ui/TextFieldWithPopupHandlerUI.java (SearchExtension)

//! What was searched for in a search field before (`SearchTextField`'s history). A press on the field's icon or its
//! shortcut lists it under the field, Alt+Up goes through it, and what is in the field joins it when the list opens and when
//! the field loses the focus. The owner keeps the texts: it gives those from last time and hears of a change.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, EventEmitter, Focusable as _, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, ParentElement, Pixels, Render, SharedString, Styled as _, Subscription, Window, canvas, div, point, px,
};

use crate::ActiveTheme as _;
use crate::field_extensions::Extension;
use crate::help_tooltip::HelpTooltip;
use crate::list_popup::{ListEntry, ListItem, ListStyle};
use crate::popup_menu::{ActionKeystrokes, ActionShortcuts, ActionTexts, ContextMenu};
use crate::text_field::TextField;

const SHOW: &str = "ShowSearchHistory";
/// `myHistorySize`.
const SIZE: usize = 5;
/// `processMouseEvent`: a press this near to the field's left edge opens the list.
const ICON_WIDTH: f32 = 28.;
/// `AbstractPopup.defaultPointUnderneathOf`.
const LIST_LEFT: f32 = 2.;
/// `PopupChooserBuilder.myVisibleRowCount`.
const VISIBLE_ROWS: usize = 15;
/// UIBundle `message.noMatchesFound`, which `ListWithFilter` gives a popup's list.
const NO_MATCHES_FOUND: &str = "No matches found";

pub enum SearchHistoryEvent {
    /// The texts changed: the owner stores them.
    Changed,
    /// One was chosen from the list and is in the field (`createItemChosenCallback`).
    Chosen,
}

pub struct SearchHistory {
    field: Entity<TextField>,
    /// `MyModel.myFullList`, the last one first.
    texts: Vec<String>,
    /// `myCurrentHistoryIndex`.
    current: usize,
    remembers_on_blur: bool,
    place: Rc<Cell<Bounds<Pixels>>>,
    popup: ContextMenu,
    /// Whether the field had the focus, and what tells that it lost it.
    focused: bool,
    subscriptions: Vec<Subscription>,
}

impl EventEmitter<SearchHistoryEvent> for SearchHistory {}

impl SearchHistory {
    pub fn new(field: &Entity<TextField>, texts: Vec<String>, cx: &mut App) -> Entity<Self> {
        let field = field.clone();
        field.update(cx, |field, _| {
            field.claim_keys(&["alt-up", "alt-down"]);
            field.clear_on_escape();
        });
        cx.new(|_| Self {
            field,
            texts,
            current: 0,
            remembers_on_blur: true,
            place: Default::default(),
            popup: Default::default(),
            focused: false,
            subscriptions: Vec::new(),
        })
    }

    /// Leaves it to the owner to remember a text (`onFocusLost` overridden).
    pub fn remember_on_blur(&mut self, remembers: bool) {
        self.remembers_on_blur = remembers;
    }

    /// `reset`: the texts as they are stored, a line each.
    pub fn from_stored(stored: &str) -> Vec<String> {
        stored.split('\n').filter(|text| !text.is_empty()).map(str::to_owned).collect()
    }

    pub fn stored(&self) -> String {
        self.shown().join("\n")
    }

    /// `getHistory`.
    fn shown(&self) -> &[String] {
        &self.texts[..self.texts.len().min(SIZE)]
    }

    pub fn is_open(&self) -> bool {
        self.popup.is_open()
    }

    /// `addCurrentTextToHistory`, `MyModel.addElement`.
    pub fn remember(&mut self, cx: &mut Context<Self>) {
        let text = self.field.read(cx).text().trim().to_owned();
        if text.is_empty() {
            return;
        }
        match self.texts.iter().position(|known| known.to_lowercase() == text.to_lowercase()) {
            Some(0) => return,
            Some(index) => _ = self.texts.remove(index),
            None if self.texts.len() >= SIZE => _ = self.texts.pop(),
            None => {}
        }
        self.texts.insert(0, text);
        cx.emit(SearchHistoryEvent::Changed);
        cx.notify();
    }

    /// `showPopup`.
    pub fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.remember(cx);
        if self.popup.is_open() {
            return;
        }
        let texts = self.shown().to_vec();
        let entry = |(index, text): (usize, &String)| ListEntry::Item(ListItem::new(index.to_string(), SharedString::from(text.clone())));
        let entries = texts.iter().enumerate().map(entry).collect();
        let style = ListStyle {
            chooser: true,
            grouped_renderer: true,
            max_rows: Some(VISIBLE_ROWS),
            empty_text: Some(NO_MATCHES_FOUND),
            background: Some(cx.theme().color_or("List.background", 0x191A1C)),
            ..ListStyle::default()
        };
        let place = self.place.get().bottom_left() + point(px(LIST_LEFT), px(0.));
        let choose = move |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
            let Some(text) = id.parse().ok().and_then(|index: usize| texts.get(index)) else { return };
            this.put(text, cx);
            this.remember(cx);
            TextField::focus(&this.field, window, cx);
            cx.emit(SearchHistoryEvent::Chosen);
        };
        ContextMenu::show_list_styled(self, |this| &mut this.popup, entries, place, style, choose, window, cx);
    }

    /// `showPrevHistoryItem`, which goes to the oldest one from the last.
    fn previous(&mut self, cx: &mut Context<Self>) {
        let text = self.field.read(cx).text().to_owned();
        if !self.texts.contains(&text) {
            self.remember(cx);
        }
        let count = self.shown().len();
        if count < 2 {
            return;
        }
        self.current = self.current.checked_sub(1).unwrap_or(count - 1).min(count - 1);
        let text = self.texts[self.current].clone();
        self.put(&text, cx);
    }

    /// `JTextComponent.setText`: the caret goes after the text.
    fn put(&self, text: &str, cx: &mut Context<Self>) {
        self.field.update(cx, |field, cx| {
            field.set_text(text, cx);
            field.move_to_end(cx);
        });
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.field.read(cx).is_focused(window) {
            return;
        }
        let alt = event.keystroke.modifiers == gpui::Modifiers::alt();
        match event.keystroke.key.as_str() {
            // `SHOW_HISTORY_KEYSTROKE`, whatever the keymap has.
            "down" if alt => self.show(window, cx),
            // `ALT_SHOW_HISTORY_KEYSTROKE`.
            "up" if alt => self.previous(cx),
            _ if ActionKeystrokes::matches(SHOW, &event.keystroke, cx) => self.show(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// `processMouseEvent`: the list opens at the press, unless there was nothing in it.
    fn pressed(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.place.get();
        let on_icon = place.contains(&event.position) && event.position.x - place.left() < px(ICON_WIDTH);
        if !on_icon || event.click_count != 1 || self.texts.is_empty() || !self.field.read(cx).is_enabled() {
            return;
        }
        TextField::focus(&self.field, window, cx);
        cx.defer_in(window, |this, window, cx| this.show(window, cx));
    }

    /// The field's icon (`SearchExtension`), whose tooltip names the shortcut.
    pub fn icon(cx: &App) -> Extension {
        let text = ActionTexts::message("messages.IdeBundle", "tooltip.recent.search", &[], cx).unwrap_or_else(|| "Recent Search".into());
        let tooltip = HelpTooltip::new(text).shortcut(ActionShortcuts::text(SHOW, cx));
        Extension { tooltip: Some(tooltip), ..Extension::search(true) }
    }

    /// Gives the field in `element`, which is as large as the field, its history: its keys, the press on its icon and its list.
    pub fn install<E: InteractiveElement + ParentElement>(this: &Entity<Self>, element: E) -> E {
        let (keys, mouse) = (this.clone(), this.clone());
        crate::popup_window::opens_popup(element)
            .capture_key_down(move |event, window, cx| keys.update(cx, |this, cx| this.key(event, window, cx)))
            .capture_any_mouse_down(move |event, window, cx| {
                if event.button == MouseButton::Left {
                    mouse.update(cx, |this, cx| this.pressed(event, window, cx));
                }
            })
            .child(div().absolute().top_0().left_0().size_full().child(this.clone()))
    }

    /// `onFocusLost`.
    fn focus_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.field.read(cx).has_focus(window);
        if std::mem::replace(&mut self.focused, focused) && !focused && self.remembers_on_blur {
            self.remember(cx);
        }
    }
}

impl Render for SearchHistory {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.subscriptions.is_empty() {
            let focus = self.field.focus_handle(cx);
            self.focused = self.field.read(cx).has_focus(window);
            self.subscriptions = vec![
                cx.on_focus(&focus, window, Self::focus_changed),
                cx.on_blur(&focus, window, Self::focus_changed),
                cx.observe_window_activation(window, Self::focus_changed),
            ];
        }
        let place = self.place.clone();
        div()
            .size_full()
            .child(canvas(move |bounds, _, _| place.set(bounds), |_, _, _, _| {}).absolute().size_full())
            .children(self.popup.render(window))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    use super::*;
    use crate::form::BorderedField;

    struct Form(Entity<TextField>, Entity<SearchHistory>, gpui::FocusHandle);

    impl Render for Form {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(BorderedField::new(self.0.clone(), 171.).history(&self.1, cx))
                .child(div().track_focus(&self.2).size(px(10.)))
        }
    }

    fn form<'a>(texts: &[&str], cx: &'a mut TestAppContext) -> (Entity<TextField>, Entity<SearchHistory>, VisualTestContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            crate::text_field::bind_keys(cx);
        });
        let texts = texts.iter().map(|text| (*text).to_owned()).collect();
        let (form, cx) = cx.add_window_view(|_, cx| {
            let field = cx.new(TextField::new);
            let history = SearchHistory::new(&field, texts, cx);
            Form(field, history, cx.focus_handle())
        });
        let (field, history) = form.read_with(&cx, |form, _| (form.0.clone(), form.1.clone()));
        cx.run_until_parked_with_frame();
        (field, history, cx)
    }

    /// The reference build's, from the same texts.
    #[gpui::test]
    fn remembers_five(cx: &mut TestAppContext) {
        let (field, history, mut cx) = form(&["zebra", "color scheme", "font", "keymap"], cx);
        let cx = &mut cx;
        let after = [
            (" FONT ", "FONT zebra color scheme keymap"),
            ("zebra", "zebra FONT color scheme keymap"),
            ("a", "a zebra FONT color scheme keymap"),
            ("b", "b a zebra FONT color scheme"),
            ("c", "c b a zebra FONT"),
            ("   ", "c b a zebra FONT"),
            ("C", "c b a zebra FONT"),
        ];
        for (text, texts) in after {
            field.update(cx, |field, cx| field.set_text(text, cx));
            history.update(cx, |history, cx| history.remember(cx));
            assert_eq!(history.read_with(cx, |history, _| history.stored()).replace('\n', " "), texts, "{text:?}");
        }
        assert_eq!(SearchHistory::from_stored("c\nb\n\n a"), ["c", "b", " a"]);
    }

    /// The reference build's.
    #[gpui::test]
    fn goes_back(cx: &mut TestAppContext) {
        let (field, history, mut cx) = form(&["color scheme", "font", "keymap"], cx);
        let cx = &mut cx;
        cx.update(|window, cx| TextField::focus(&field, window, cx));
        let next = |cx: &mut VisualTestContext| {
            cx.simulate_keystrokes("alt-up");
            field.read_with(cx, |field, _| (field.text().to_owned(), field.caret(), field.has_selection()))
        };
        for text in ["keymap", "font", "color scheme", "keymap", "font", "color scheme"] {
            assert_eq!(next(cx), (text.to_owned(), text.len(), false));
        }
        field.update(cx, |field, cx| field.set_text("zebra", cx));
        assert_eq!((next(cx).0, next(cx).0), ("keymap".into(), "font".into()));
        assert_eq!(history.read_with(cx, |history, _| history.stored()), "zebra\ncolor scheme\nfont\nkeymap");
    }

    #[gpui::test]
    fn lists_them(cx: &mut TestAppContext) {
        let (field, history, mut cx) = form(&["color scheme", "font", "keymap"], cx);
        let cx = &mut cx;
        let owner = cx.update(|window, _| window.window_handle());
        let list = |cx: &mut VisualTestContext| {
            cx.run_until_parked_with_frame();
            let window = cx.windows().into_iter().find(|window| *window != owner).expect("the list");
            VisualTestContext::from_window(window, cx)
        };
        // Beside the icon a press is the field's own.
        cx.simulate_click(point(px(29.), px(17.)), Modifiers::default());
        cx.run_until_parked_with_frame();
        assert_eq!(cx.windows(), [owner]);

        // What is in the field is remembered first.
        field.update(cx, |field, cx| field.set_text("tabs", cx));
        cx.simulate_click(point(px(16.), px(17.)), Modifiers::default());
        let mut popup = list(cx);
        let border = crate::popup_window::border_inset(popup.update(|_, cx| crate::popup_window::default_content_border(cx)));
        let place = popup.update(|window, _| window.bounds());
        let frame = cx.update(|window, _| window.bounds().origin);
        assert_eq!(place.origin - frame, point(px(2. - border), px(34. - border)));
        assert_eq!(f32::from(place.size.height), 4. * 24. + 16. + 2. * border);
        popup.simulate_keystrokes("down enter");
        cx.run_until_parked_with_frame();
        assert_eq!(cx.windows(), [owner]);
        let shown = |cx: &mut VisualTestContext| field.read_with(cx, |field, _| (field.text().to_owned(), field.caret()));
        assert_eq!(shown(cx), ("color scheme".into(), 12));
        assert_eq!(history.read_with(cx, |history, _| history.stored()), "color scheme\ntabs\nfont\nkeymap");
        assert!(cx.update(|window, cx| field.read(cx).is_focused(window)));

        // The key; Escape leaves the text.
        cx.simulate_keystrokes("alt-down");
        list(cx).simulate_keystrokes("down escape");
        cx.run_until_parked_with_frame();
        assert_eq!((cx.windows().len(), shown(cx).0), (1, "color scheme".into()));
    }

    #[gpui::test]
    fn remembers_as_the_focus_goes(cx: &mut TestAppContext) {
        let (field, history, mut cx) = form(&[], cx);
        let cx = &mut cx;
        let owner = cx.update(|window, _| window.window_handle());
        // Nothing to list.
        cx.simulate_click(point(px(16.), px(17.)), Modifiers::default());
        cx.run_until_parked_with_frame();
        assert_eq!(cx.windows(), [owner]);
        // The key opens the list all the same.
        cx.update(|window, cx| TextField::focus(&field, window, cx));
        cx.simulate_keystrokes("alt-down");
        cx.run_until_parked_with_frame();
        let list = cx.windows().into_iter().find(|window| *window != owner).expect("the list");
        let mut list = VisualTestContext::from_window(list, cx);
        let border = crate::popup_window::border_inset(list.update(|_, cx| crate::popup_window::default_content_border(cx)));
        assert_eq!(list.update(|window, _| window.bounds().size), gpui::size(px(256. + 2. * border), px(268. + 2. * border)));
        list.simulate_keystrokes("escape");

        let other = cx.update(|window, cx| {
            window.activate_window();
            cx.focus_handle()
        });
        cx.run_until_parked_with_frame();
        for (remembers, stored) in [(false, ""), (true, "font")] {
            history.update(cx, |history, _| history.remember_on_blur(remembers));
            cx.update(|window, cx| TextField::focus(&field, window, cx));
            field.update(cx, |field, cx| field.set_text("font", cx));
            cx.run_until_parked_with_frame();
            cx.update(|window, cx| window.focus(&other, cx));
            cx.run_until_parked_with_frame();
            assert_eq!(history.read_with(cx, |history, _| history.stored()), stored);
        }
    }
}
