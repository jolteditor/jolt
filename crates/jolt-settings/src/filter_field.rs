// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-api/src/com/intellij/ui/FilterComponent.java
// - platform/platform-impl/src/com/intellij/ide/ui/customization/CustomizableActionsPanel.java (setupFilterComponent)

//! A search field with a history that filters something once its text stays the same for a moment.

use std::time::Duration;

use gpui::{
    AppContext as _, Context, Entity, EventEmitter, Focusable, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Styled as _, Subscription, Window, div,
};
use jolt_ui::PerformAction;
use jolt_ui::field_extensions::Extension;
use jolt_ui::form::BorderedField;
use jolt_ui::search_history::{SearchHistory, SearchHistoryEvent};
use jolt_ui::text_field::{TextField, TextFieldEvent};

/// `FilterComponent.onChange`.
const CHANGE_DELAY: Duration = Duration::from_millis(100);

pub enum FilterEvent {
    /// `FilterComponent.filter`.
    Filter,
    /// Up, Down, Home or End pressed while there is a text, in a field that has [`FilterField::moves_in_matches`].
    Move(&'static str),
}

/// `FilterComponent`.
pub struct FilterField {
    field: Entity<TextField>,
    history: Entity<SearchHistory>,
    width: f32,
    /// Bumped by each change, which replaces a filtering that waits.
    request: u64,
    keys: Option<Subscription>,
}

impl EventEmitter<FilterEvent> for FilterField {}

impl Focusable for FilterField {
    fn focus_handle(&self, cx: &gpui::App) -> gpui::FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl FilterField {
    /// One whose texts are kept under `key`.
    pub fn new(key: &'static str, cx: &mut Context<Self>) -> Self {
        let field = cx.new(TextField::new);
        cx.subscribe(&field, |this, _, _: &TextFieldEvent, cx| this.text_changed(cx)).detach();
        let history = crate::storage::search_history(&field, key, cx);
        cx.subscribe(&history, |this, _, event: &SearchHistoryEvent, cx| {
            if matches!(event, SearchHistoryEvent::Chosen) {
                this.filter(cx);
            }
        })
        .detach();
        Self { field, history, width: 0., request: 0, keys: None }
    }

    /// The keys that move the caret move among what matches instead (`adjustSelection`).
    pub fn moves_in_matches(&mut self, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        self.keys = Some(cx.intercept_keystrokes(move |event, window, cx| {
            let key = match event.keystroke.key.as_str() {
                "up" => "up",
                "down" => "down",
                "home" => "home",
                "end" => "end",
                _ => return,
            };
            let modifiers = event.keystroke.modifiers;
            if modifiers.platform || modifiers.control || modifiers.alt || modifiers.shift {
                return;
            }
            let Some(this) = this.upgrade() else { return };
            if !this.read(cx).field.read(cx).has_focus(window) {
                return;
            }
            // Without a text the keys do nothing.
            if !this.read(cx).text(cx).is_empty() {
                this.update(cx, |_, cx| cx.emit(FilterEvent::Move(key)));
            }
            cx.stop_propagation();
        }));
    }

    pub fn text(&self, cx: &gpui::App) -> String {
        self.field.read(cx).text().to_owned()
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.field.update(cx, |field, cx| field.set_text("", cx));
    }

    /// The width it is laid out in.
    pub fn set_width(&mut self, width: f32, cx: &mut Context<Self>) {
        if self.width != width {
            self.width = width;
            cx.notify();
        }
    }

    /// `userTriggeredFilter`, at once.
    fn filter(&mut self, cx: &mut Context<Self>) {
        self.request += 1;
        cx.emit(FilterEvent::Filter);
    }

    fn text_changed(&mut self, cx: &mut Context<Self>) {
        self.request += 1;
        let request = self.request;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CHANGE_DELAY).await;
            let filter = |this: &mut Self, cx: &mut Context<Self>| {
                if this.request == request {
                    cx.emit(FilterEvent::Filter);
                }
            };
            this.update(cx, filter).ok();
        })
        .detach();
        cx.notify();
    }

    /// Enter filters and goes no further, and a `JTextField` does nothing with Up and Down.
    fn action(&mut self, action: &PerformAction, _: &mut Window, cx: &mut Context<Self>) {
        match action.id.as_ref() {
            "EditorEnter" => {
                self.history.update(cx, |history, cx| history.remember(cx));
                self.filter(cx)
            }
            "EditorUp" | "EditorDown" => {}
            _ => cx.propagate(),
        }
    }
}

impl Render for FilterField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let clear = self.field.clone();
        let field = BorderedField::new(self.field.clone(), self.width)
            .history(&self.history, cx)
            .with_extension(Extension::clear(!self.field.read(cx).text().is_empty(), move |_, cx| {
                clear.update(cx, |field, cx| field.set_text("", cx))
            }));
        div().flex_none().on_action(cx.listener(Self::action)).child(field)
    }
}
