// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/platform-impl/presentation-assistant/src/com/intellij/platform/ide/impl/presentationAssistant/PresentationAssistantConfigurable.kt.

//! Appearance & Behavior | Presentation Assistant.

use std::time::Duration;

use gpui::{App, AppContext as _, Context, Entity, IntoElement, Render, SharedString, Subscription, Window};
use jolt_actions::DEFAULT_KEYMAP;
use jolt_ui::action_info_popup::{Alignment, PopupSize};
use jolt_ui::checkbox::CheckBox;
use jolt_ui::combo_box::{ComboBox, ComboBoxEvent};
use jolt_ui::form::{BorderedField, field_width};
use jolt_ui::int_text_field::{self, IntTextField};
use jolt_ui::text_field::{TextField, TextFieldEvent};

use super::editor_general::{TINY, field};
use crate::form::{Cell, Row, SMALL_GAP, layout};
use crate::presentation_assistant::{ADDITIONAL_KEYMAP, KeymapKind, PresentationAssistant, ShownKeymap};
use crate::text::{control_text, message};
use crate::{KeymapSchemes, Keymaps};

pub const ID: &str = "com.intellij.platform.ide.impl.presentationAssistant.PresentationAssistantConfigurable";

const BUNDLE: &str = "messages.IdeBundle";
/// `textField()`'s `COLUMNS_SHORT`.
const SHORT: usize = 18;

const TOGGLE: &str = "presentation.assistant.configurable.toggle";
const SIZE: &str = "presentation.assistant.configurable.popup.size";
const DURATION: &str = "presentation.assistant.configurable.duration";
const SECONDS: &str = "presentation.assistant.configurable.duration.seconds";
const POSITION: &str = "presentation.assistant.configurable.popup.position";
const KEYMAPS: &str = "presentation.assistant.configurable.keymap.group";
const MAIN: &str = "presentation.assistant.configurable.keymap.main";
const ADDITIONAL: &str = "presentation.assistant.configurable.keymap.additional";
const LABEL: &str = "presentation.assistant.configurable.keymap.label";

/// What the page shows, or the settings have.
#[derive(Clone, Debug, PartialEq)]
struct Values {
    is_on: bool,
    size: PopupSize,
    seconds: u64,
    /// None where the popups were dragged elsewhere.
    alignment: Option<Alignment>,
    keymap: String,
    label: String,
    shows_additional: bool,
    additional: String,
    additional_label: String,
}

impl Values {
    fn read(cx: &App) -> Self {
        let options = PresentationAssistant::get(cx);
        Self {
            is_on: options.is_on,
            size: options.popups.size,
            seconds: options.popups.duration.as_secs(),
            alignment: Some(options.popups.alignment).filter(|_| options.popups.delta.is_none()),
            label: options.label(cx).to_string(),
            keymap: options.keymap.name.clone(),
            shows_additional: options.shows_additional,
            additional_label: options.additional_label(cx).to_string(),
            additional: options.additional.name,
        }
    }

    /// Writes what is different from `saved` alone, as each input is bound to a setting of its own (`bindSetting`).
    fn write(&self, saved: &Self, cx: &mut App) {
        PresentationAssistant::change(cx, |options| {
            options.is_on = self.is_on;
            options.popups.size = self.size;
            if self.seconds != saved.seconds {
                options.popups.duration = Duration::from_secs(self.seconds);
            }
            if self.alignment != saved.alignment {
                (options.popups.alignment, options.popups.delta) = (self.alignment.unwrap_or_default(), None);
            }
            let shown = |keymap: &mut ShownKeymap, name: &str, label: &str, saved: &str| {
                keymap.name = name.to_owned();
                if label != saved {
                    keymap.label = Some(label.to_owned());
                }
            };
            shown(&mut options.keymap, &self.keymap, &self.label, &saved.label);
            options.shows_additional = self.shows_additional;
            shown(&mut options.additional, &self.additional, &self.additional_label, &saved.additional_label);
        });
    }

    /// What was changed elsewhere since `saved`, but for what the user has changed here.
    fn follow(&mut self, saved: &Self, now: &Self) {
        fn follow<T: Clone + PartialEq>(shown: &mut T, saved: &T, now: &T) {
            if shown == saved {
                *shown = now.clone();
            }
        }
        follow(&mut self.is_on, &saved.is_on, &now.is_on);
        follow(&mut self.size, &saved.size, &now.size);
        follow(&mut self.seconds, &saved.seconds, &now.seconds);
        follow(&mut self.alignment, &saved.alignment, &now.alignment);
        follow(&mut self.keymap, &saved.keymap, &now.keymap);
        follow(&mut self.label, &saved.label, &now.label);
        follow(&mut self.shows_additional, &saved.shows_additional, &now.shows_additional);
        follow(&mut self.additional, &saved.additional, &now.additional);
        follow(&mut self.additional_label, &saved.additional_label, &now.additional_label);
    }
}

/// `PresentationAssistantConfigurable`.
pub struct PresentationAssistantPage {
    shown: Values,
    saved: Values,
    keymaps: Vec<KeymapKind>,
    /// With those that are shown only here: the other system's, and one that is no more.
    additional_keymaps: Vec<KeymapKind>,
    size: Entity<ComboBox>,
    seconds: Entity<TextField>,
    alignment: Entity<ComboBox>,
    keymap: Entity<ComboBox>,
    label: Entity<TextField>,
    additional: Entity<ComboBox>,
    additional_label: Entity<TextField>,
    width: f32,
    preferred_width: f32,
    _subscriptions: Vec<Subscription>,
}

pub fn search_hits(cx: &mut App) -> Vec<SharedString> {
    let mut hits: Vec<SharedString> =
        [TOGGLE, SIZE, DURATION, SECONDS, POSITION, KEYMAPS, MAIN, ADDITIONAL, LABEL].map(|key| message(BUNDLE, key, cx)).into();
    hits.extend(PopupSize::ALL.map(|size| size.name(cx)));
    hits.extend(Alignment::ALL.map(|alignment| alignment.name(cx)));
    hits
}

impl PresentationAssistantPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let saved = Values::read(cx);
        Self::with(saved.clone(), saved, cx)
    }

    fn with(shown: Values, saved: Values, cx: &mut Context<Self>) -> Self {
        let schemes = KeymapSchemes::get(cx);
        let mut names = cx.try_global::<Keymaps>().map(|keymaps| schemes.names(&keymaps.bundled.clone())).unwrap_or_default();
        // `allKeymaps` has it on macOS too, where the Keymap page doesn't offer it.
        if !names.iter().any(|name| name == DEFAULT_KEYMAP) {
            names.insert(0, DEFAULT_KEYMAP.to_owned());
        }
        let keymaps: Vec<_> = names.iter().map(|name| KeymapKind::of(name, cx)).collect();
        let mut additional_keymaps = keymaps.clone();
        for name in [ADDITIONAL_KEYMAP, &shown.additional] {
            if !additional_keymaps.iter().any(|kind| kind.name == name) {
                additional_keymaps.insert(0, KeymapKind::of(name, cx));
            }
        }
        let combo = |items: Vec<SharedString>, selected: Option<usize>, cx: &mut Context<Self>| {
            cx.new(|cx| ComboBox::new(items, selected.unwrap_or(usize::MAX), cx))
        };
        let size = combo(PopupSize::ALL.map(|size| size.name(cx)).into(), PopupSize::ALL.iter().position(|size| *size == shown.size), cx);
        let alignment = combo(
            Alignment::ALL.map(|alignment| alignment.name(cx)).into(),
            Alignment::ALL.iter().position(|alignment| Some(*alignment) == shown.alignment),
            cx,
        );
        // The names as the keymaps' settings have them (`getPresentableName`).
        let presentable = names.iter().map(|name| schemes.presentable_name(name).into()).collect();
        // `toKeymap`: the first one for a name that is no more.
        let keymap = combo(presentable, Some(names.iter().position(|name| *name == shown.keymap).unwrap_or(0)), cx);
        let additional = combo(
            additional_keymaps.iter().map(|kind| kind.display_name.clone()).collect(),
            additional_keymaps.iter().position(|kind| kind.name == shown.additional),
            cx,
        );
        additional.update(cx, |combo, cx| combo.set_enabled(shown.shows_additional, cx));
        let seconds = field(&shown.seconds.to_string(), cx);
        let (label, additional_label) = (field(&shown.label, cx), field(&shown.additional_label, cx));
        let subscriptions = vec![
            cx.subscribe(&size, |page, _, ComboBoxEvent::Changed(index), cx| {
                page.change(|values| values.size = PopupSize::ALL[*index], cx)
            }),
            cx.subscribe(&alignment, |page, _, ComboBoxEvent::Changed(index), cx| {
                page.change(|values| values.alignment = Some(Alignment::ALL[*index]), cx);
            }),
            // Another keymap has a label of its own.
            cx.subscribe(&keymap, |page, _, ComboBoxEvent::Changed(index), cx| {
                let kind = page.keymaps[*index].clone();
                page.label.update(cx, |field, cx| field.set_text(&kind.default_label, cx));
                page.change(|values| (values.keymap, values.label) = (kind.name, kind.default_label.to_string()), cx);
            }),
            cx.subscribe(&additional, |page, _, ComboBoxEvent::Changed(index), cx| {
                let kind = page.additional_keymaps[*index].clone();
                page.additional_label.update(cx, |field, cx| field.set_text(&kind.default_label, cx));
                page.change(|values| (values.additional, values.additional_label) = (kind.name, kind.default_label.to_string()), cx);
            }),
            cx.subscribe(&seconds, |page, field, _: &TextFieldEvent, cx| {
                let seconds = int_text_field::value(&field, None, cx).and_then(|seconds| u64::try_from(seconds).ok());
                page.change(|values| values.seconds = seconds.unwrap_or(values.seconds), cx);
            }),
            cx.subscribe(&label, |page, field, _: &TextFieldEvent, cx| {
                let label = field.read(cx).text().to_owned();
                page.change(|values| values.label = label, cx);
            }),
            cx.subscribe(&additional_label, |page, field, _: &TextFieldEvent, cx| {
                let label = field.read(cx).text().to_owned();
                page.change(|values| values.additional_label = label, cx);
            }),
            cx.observe_global::<PresentationAssistant>(|page, cx| page.follow_settings(cx)),
        ];
        Self {
            shown,
            saved,
            keymaps,
            additional_keymaps,
            size,
            seconds,
            alignment,
            keymap,
            label,
            additional,
            additional_label,
            width: 0.,
            preferred_width: 0.,
            _subscriptions: subscriptions,
        }
    }

    /// An input also shows what is changed elsewhere, such as in the popups' menu.
    fn follow_settings(&mut self, cx: &mut Context<Self>) {
        let now = Values::read(cx);
        if now != self.saved {
            let mut shown = self.shown.clone();
            shown.follow(&self.saved, &now);
            *self = Self { width: self.width, ..Self::with(shown, now, cx) };
            cx.notify();
        }
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    pub fn preferred_width(&self) -> f32 {
        self.preferred_width
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        self.shown != self.saved || int_text_field::is_changed(&self.seconds, self.saved.seconds, cx)
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        if self.shown != self.saved {
            let saved = std::mem::replace(&mut self.saved, self.shown.clone());
            self.shown.write(&saved, cx);
        }
        cx.notify();
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        *self = Self::new(cx);
        cx.notify();
    }

    fn change(&mut self, change: impl FnOnce(&mut Values), cx: &mut Context<Self>) {
        change(&mut self.shown);
        cx.notify();
    }

    fn check_box(
        &self,
        id: &'static str,
        key: &str,
        on: bool,
        set: fn(&mut Self, bool, &mut Context<Self>),
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Cell {
        let text = control_text(BUNDLE, key, cx);
        let width = CheckBox::width(&text, window, cx);
        let page = cx.weak_entity();
        let check_box = CheckBox::new(id, text.clone(), on).on_toggle(move |on, _, cx| {
            page.update(cx, |page, cx| {
                set(page, on, cx);
                cx.notify();
            })
            .ok();
        });
        Cell::checkbox(check_box, width).searchable(text)
    }

    /// A keymap's combo box and its label's field, each with its name before it.
    fn keymap_cells(
        &self,
        combo: &Entity<ComboBox>,
        label: &Entity<TextField>,
        enabled: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> [Cell; 3] {
        let width = field_width(SHORT, window, cx);
        let name = Cell::label_enabled(control_text(BUNDLE, LABEL, cx), enabled, window, cx).gap(SMALL_GAP);
        [combo_cell(combo, window, cx), name, Cell::field(BorderedField::new(label.clone(), width).enabled(enabled), width)]
    }
}

fn combo_cell(combo: &Entity<ComboBox>, window: &Window, cx: &App) -> Cell {
    let width = combo.read(cx).preferred_width(window, cx);
    Cell::combo(combo.clone(), width).searchable_items(super::appearance::items(combo, cx))
}

impl Render for PresentationAssistantPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let toggle = self.check_box("assistant", TOGGLE, self.shown.is_on, |page, on, _| page.shown.is_on = on, window, cx);
        let additional = self.check_box(
            "additional-keymap",
            ADDITIONAL,
            self.shown.shows_additional,
            |page, on, cx| {
                page.shown.shows_additional = on;
                page.additional.update(cx, |combo, cx| combo.set_enabled(on, cx));
            },
            window,
            cx,
        );
        let width = field_width(TINY, window, cx);
        let seconds = Cell::field(IntTextField::new(self.seconds.clone(), width), width).gap(SMALL_GAP);
        let main = Cell::label(control_text(BUNDLE, MAIN, cx), window, cx).gap(SMALL_GAP);
        let mut main_row = vec![main];
        main_row.extend(self.keymap_cells(&self.keymap, &self.label, true, window, cx));
        let mut additional_row = vec![additional.gap(SMALL_GAP)];
        additional_row.extend(self.keymap_cells(&self.additional, &self.additional_label, self.shown.shows_additional, window, cx));
        let labeled = |key: &str, cells: Vec<Cell>, cx: &App| Row::labeled(control_text(BUNDLE, key, cx), cells).indent(1);
        let (size, position) = (combo_cell(&self.size, window, cx), combo_cell(&self.alignment, window, cx));
        let unit = Cell::label(message(BUNDLE, SECONDS, cx), window, cx);
        let rows = vec![
            Row::new(vec![toggle]),
            labeled(SIZE, vec![size], cx),
            labeled(DURATION, vec![seconds, unit], cx),
            labeled(POSITION, vec![position], cx),
            Row::group(message(BUNDLE, KEYMAPS, cx)).indent(1),
            Row::new(main_row).indent(2),
            Row::new(additional_row).indent(2),
        ];
        let (page, preferred_width, _) = layout(rows, Some(self.width), window, cx);
        self.preferred_width = preferred_width;
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn writes_what_was_changed_and_follows_the_rest(cx: &mut gpui::TestAppContext) {
        let folder = tempfile::tempdir().expect("a folder");
        crate::storage::use_test_folder(folder.path().join("settings"));
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            crate::presentation_assistant::load(cx);
        });
        let page = cx.new(PresentationAssistantPage::new);
        page.update(cx, |page, cx| {
            assert!(!page.is_modified(cx));
            page.shown.is_on = true;
            page.seconds.update(cx, |field, cx| field.set_text("7", cx));
            page.label.update(cx, |field, cx| field.set_text("Mine", cx));
        });
        // Meanwhile the popups are dragged, and shown in another size.
        cx.update(|cx| {
            PresentationAssistant::change(cx, |options| {
                (options.popups.size, options.popups.delta) = (PopupSize::Large, Some((5, 5)));
            });
        });
        page.update(cx, |page, cx| {
            assert_eq!((page.shown.size, page.shown.alignment, page.shown.seconds), (PopupSize::Large, None, 7));
            assert!(page.shown.is_on && page.is_modified(cx));
            page.apply(cx);
            assert!(!page.is_modified(cx));
            let options = PresentationAssistant::get(cx);
            assert_eq!((options.is_on, options.popups.duration, options.popups.delta), (true, Duration::from_secs(7), Some((5, 5))));
            assert_eq!((options.keymap.label, options.additional.label), (Some("Mine".to_owned()), None));
            // Any place chosen takes the offset away, also the one they were dragged from.
            page.change(|values| values.alignment = Some(Alignment::BottomCenter), cx);
            page.apply(cx);
            assert_eq!(PresentationAssistant::get(cx).popups.delta, None);
        });
    }
}
