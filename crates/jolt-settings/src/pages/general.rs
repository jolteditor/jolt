// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/GeneralSettingsConfigurable.kt
// - platform/ide-core/src/com/intellij/ide/GeneralSettings.kt

//! The Appearance & Behavior > System Settings page (`GeneralSettingsConfigurable`).

use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, Global, IntoElement, ParentElement, Render, SharedString, Styled, Subscription, Window, div, px,
};
use jolt_ui::browse_field::{Browse, BrowseField};
use jolt_ui::checkbox::{CheckBox, RadioGroup};
use jolt_ui::form::field_width;
use jolt_ui::int_text_field::{self, IntTextField};
use jolt_ui::text_field::{TextField, TextFieldEvent};
use serde_json::{Value, json};

use crate::form::{BUTTON_GROUP_HEADER_BOTTOM_GAP, Cell, Row, SMALL_GAP, SMALL_ROW_GAP, layout};
use crate::text::message;

const IDE: &str = "messages.IdeBundle";
const PROJECT: &str = "messages.ProjectConceptBundle";

pub const ID: &str = "preferences.general";

/// `COLUMNS_MEDIUM`.
const COLUMNS_MEDIUM: usize = 25;

/// `GeneralSettings`.
#[derive(Clone, Debug, PartialEq)]
pub struct GeneralOptions {
    /// `autoSaveIfInactive`.
    pub save_when_idle: bool,
    /// `inactiveTimeout`, in seconds.
    pub idle_seconds: u64,
    /// `autoSaveFiles`.
    pub save_on_deactivation: bool,
    /// `autoSyncFiles`.
    pub sync_on_activation: bool,
    /// `backgroundSyncFiles`.
    pub sync_in_background: bool,
    /// `processCloseConfirmation`.
    pub process_closing: ProcessClosing,
}

/// `ProcessCloseConfirmation`: what to do with a running program when its tab or project is closed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProcessClosing {
    #[default]
    Ask,
    Terminate,
    /// Keeps the program running where that is possible, as in a terminal on a server.
    Disconnect,
}

impl ProcessClosing {
    const ALL: [(Self, &'static str); 3] = [(Self::Ask, "ASK"), (Self::Terminate, "TERMINATE"), (Self::Disconnect, "DISCONNECT")];
}

impl Default for GeneralOptions {
    fn default() -> Self {
        Self {
            save_when_idle: false,
            idle_seconds: 15,
            save_on_deactivation: true,
            sync_on_activation: true,
            sync_in_background: true,
            process_closing: ProcessClosing::Ask,
        }
    }
}

impl Global for GeneralOptions {}

/// `SAVE_FILES_AFTER_IDLE_SEC`.
const IDLE_SECONDS: std::ops::RangeInclusive<i32> = 1..=300;

impl GeneralOptions {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }

    /// How long nothing must happen before files are saved, if they are.
    pub fn save_after_idle(cx: &App) -> Option<Duration> {
        let options = Self::get(cx);
        options.save_when_idle.then(|| Duration::from_secs(options.idle_seconds))
    }

    pub(crate) fn load(value: &Value) -> Self {
        let default = Self::default();
        let flag = |name: &str, default: bool| value[name].as_bool().unwrap_or(default);
        Self {
            save_when_idle: flag("autoSaveIfInactive", default.save_when_idle),
            // `UINumericRange.fit`.
            idle_seconds: value["inactiveTimeout"]
                .as_u64()
                .map_or(default.idle_seconds, |seconds| seconds.clamp(*IDLE_SECONDS.start() as u64, *IDLE_SECONDS.end() as u64)),
            save_on_deactivation: flag("autoSaveFiles", default.save_on_deactivation),
            sync_on_activation: flag("autoSyncFiles", default.sync_on_activation),
            sync_in_background: flag("backgroundSyncFiles", default.sync_in_background),
            process_closing: ProcessClosing::ALL
                .into_iter()
                .find(|(_, name)| value["processCloseConfirmation"] == *name)
                .map_or(default.process_closing, |(closing, _)| closing),
        }
    }

    pub(crate) fn json(&self) -> Value {
        json!({
            "autoSaveIfInactive": self.save_when_idle,
            "inactiveTimeout": self.idle_seconds,
            "autoSaveFiles": self.save_on_deactivation,
            "autoSyncFiles": self.sync_on_activation,
            "backgroundSyncFiles": self.sync_in_background,
            "processCloseConfirmation": ProcessClosing::ALL.into_iter().find(|(closing, _)| *closing == self.process_closing).map(|(_, name)| name),
        })
    }
}

/// The page's texts, for the settings search.
pub(crate) fn search_hits(cx: &mut App) -> Vec<SharedString> {
    const IDE_KEYS: &[&str] = &[
        "checkbox.confirm.application.exit",
        "group.settings.process.tab.close",
        "radio.process.close.terminate",
        "radio.process.close.disconnect",
        "radio.process.close.ask",
        "settings.general.files",
        "checkbox.delete.to.trash.bin",
        "checkbox.save.files.automatically",
        "checkbox.save.files.on.frame.deactivation",
        "checkbox.safe.write",
        "settings.general.synchronization",
        "checkbox.synchronize.files.on.frame.activation",
        "checkbox.synchronize.files.in.background",
    ];
    const PROJECT_KEYS: &[&str] = &[
        "tab.title.project",
        "checkbox.reopen.last.project.on.startup",
        "label.open.project.in",
        "radio.button.open.project.in.the.new.window",
        "radio.button.open.project.in.the.same.window",
        "radio.button.confirm.window.to.open.project.in",
        "settings.general.default.directory",
    ];
    let keys = IDE_KEYS.iter().map(|key| (IDE, *key)).chain(PROJECT_KEYS.iter().map(|key| (PROJECT, *key)));
    keys.map(|(bundle, key)| message(bundle, key, cx)).collect()
}

pub struct GeneralPage {
    options: GeneralOptions,
    idle_seconds: Entity<TextField>,
    default_directory: Entity<TextField>,
    width: f32,
    preferred_width: f32,
    _subscriptions: Vec<Subscription>,
}

impl GeneralPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let options = GeneralOptions::get(cx);
        let idle_seconds = cx.new(|cx| {
            let mut field = TextField::new(cx);
            field.set_text(&options.idle_seconds.to_string(), cx);
            field
        });
        let default_directory = cx.new(TextField::new);
        let subscriptions = vec![cx.subscribe(&idle_seconds, |_, _, _: &TextFieldEvent, cx| cx.notify())];
        Self { options, idle_seconds, default_directory, width: 0., preferred_width: 0., _subscriptions: subscriptions }
    }

    /// The page's options, the time from its field if that is a number in range.
    fn current(&self, cx: &App) -> GeneralOptions {
        let seconds = int_text_field::value(&self.idle_seconds, Some(&IDLE_SECONDS), cx).map(|seconds| seconds as u64);
        GeneralOptions { idle_seconds: seconds.unwrap_or(GeneralOptions::get(cx).idle_seconds), ..self.options.clone() }
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    pub fn preferred_width(&self) -> f32 {
        self.preferred_width
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        let options = GeneralOptions::get(cx);
        self.current(cx) != options || int_text_field::is_changed(&self.idle_seconds, options.idle_seconds, cx)
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        let options = self.current(cx);
        self.options = options.clone();
        cx.set_global(options);
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        *self = Self::new(cx);
        cx.notify();
    }

    fn checkbox(&self, key: &'static str, option: fn(&mut GeneralOptions) -> &mut bool, window: &Window, cx: &mut Context<Self>) -> Cell {
        let text = message(IDE, key, cx);
        let width = CheckBox::width(&text, window, cx);
        let checked = *option(&mut self.options.clone());
        let page = cx.weak_entity();
        let check = CheckBox::new(key, text.clone(), checked).on_toggle(move |checked, _, cx| {
            page.update(cx, |page, cx| {
                *option(&mut page.options) = checked;
                cx.notify();
            })
            .ok();
        });
        Cell::checkbox(check, width).searchable(text)
    }

    fn process_radio(&self, key: &'static str, value: ProcessClosing, group: &RadioGroup, window: &Window, cx: &mut Context<Self>) -> Cell {
        let text = message(IDE, key, cx);
        let width = CheckBox::width(&text, window, cx);
        let page = cx.weak_entity();
        let radio = CheckBox::radio(key, text.clone(), self.options.process_closing == value).in_group(group).on_toggle(move |_, _, cx| {
            page.update(cx, |page, cx| {
                page.options.process_closing = value;
                cx.notify();
            })
            .ok();
        });
        Cell::checkbox(radio, width).searchable(text)
    }
}

/// A check box, or a radio button, of an option that Jolt doesn't have yet, as IntelliJ has it by default.
fn unported(bundle: &str, key: &'static str, radio: bool, chosen: bool, window: &Window, cx: &mut App) -> Cell {
    let text = message(bundle, key, cx);
    let width = CheckBox::width(&text, window, cx);
    let make = if radio { CheckBox::radio } else { CheckBox::new };
    Cell::checkbox(make(key, text.clone(), chosen).unported(), width).searchable(text)
}

impl Render for GeneralPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let seconds_width = field_width(4, window, cx);
        let directory_width = field_width(COLUMNS_MEDIUM, window, cx);
        let save_when_idle = self.options.save_when_idle;
        self.idle_seconds.update(cx, |field, cx| field.set_enabled(save_when_idle, cx));
        let directory = message(PROJECT, "settings.general.default.directory", cx);
        let directory_label = Cell::label(directory.clone(), window, cx).width;
        let autosave = Cell::comment(&message(IDE, "label.autosave.comment", cx), window, cx).unported();
        let processes = RadioGroup::default();
        let rows = vec![
            Row::new(vec![unported(IDE, "checkbox.confirm.application.exit", false, true, window, cx)]),
            Row::labeled(
                message(IDE, "group.settings.process.tab.close", cx),
                vec![
                    self.process_radio("radio.process.close.terminate", ProcessClosing::Terminate, &processes, window, cx),
                    self.process_radio("radio.process.close.disconnect", ProcessClosing::Disconnect, &processes, window, cx),
                    self.process_radio("radio.process.close.ask", ProcessClosing::Ask, &processes, window, cx),
                ],
            )
            // The groups have label columns of their own.
            .independent(),
            Row::group(message(PROJECT, "tab.title.project", cx)),
            Row::new(vec![unported(PROJECT, "checkbox.reopen.last.project.on.startup", false, true, window, cx)]).indent(1),
            Row::labeled(
                message(PROJECT, "label.open.project.in", cx),
                vec![
                    unported(PROJECT, "radio.button.open.project.in.the.new.window", true, false, window, cx),
                    unported(PROJECT, "radio.button.open.project.in.the.same.window", true, false, window, cx),
                    unported(PROJECT, "radio.button.confirm.window.to.open.project.in", true, true, window, cx),
                ],
            )
            .independent()
            .indent(1),
            Row::labeled(
                directory.clone(),
                vec![
                    Cell::field(BrowseField::new(self.default_directory.clone(), directory_width, Browse::Folder), directory_width)
                        .unported()
                        .searchable(directory.clone()),
                ],
            )
            .indent(1),
            Row::comment_at(message(IDE, "settings.general.directory.preselected", cx), directory_label + SMALL_GAP).indent(1),
            Row::group(message(IDE, "settings.general.files", cx)),
            Row::new(vec![unported(IDE, "checkbox.delete.to.trash.bin", false, true, window, cx)]).indent(1).bottom_gap(SMALL_ROW_GAP),
            Row::new(vec![
                self.checkbox("checkbox.save.files.automatically", |options| &mut options.save_when_idle, window, cx).gap(SMALL_GAP),
                Cell::field(
                    IntTextField::new(self.idle_seconds.clone(), seconds_width).range(IDLE_SECONDS).enabled(save_when_idle),
                    seconds_width,
                )
                .gap(SMALL_GAP),
                Cell::label(message(IDE, "label.inactive.timeout.sec", cx), window, cx),
            ])
            .indent(1),
            Row::new(vec![self.checkbox(
                "checkbox.save.files.on.frame.deactivation",
                |options| &mut options.save_on_deactivation,
                window,
                cx,
            )])
            .indent(1),
            Row::new(vec![unported(IDE, "checkbox.safe.write", false, true, window, cx)]).indent(1).bottom_gap(SMALL_ROW_GAP),
            Row::new(vec![Cell::label(message(IDE, "settings.general.synchronization", cx), window, cx).no_bottom_gap()])
                .bottom_gap(BUTTON_GROUP_HEADER_BOTTOM_GAP)
                .indent(1),
            Row::new(vec![self.checkbox(
                "checkbox.synchronize.files.on.frame.activation",
                |options| &mut options.sync_on_activation,
                window,
                cx,
            )])
            .indent(2),
            Row::new(vec![self.checkbox(
                "checkbox.synchronize.files.in.background",
                |options| &mut options.sync_in_background,
                window,
                cx,
            )])
            .indent(2),
            Row::new(vec![autosave]).top_gap(SMALL_ROW_GAP).indent(1),
        ];
        let (form, width, height) = layout(rows, Some(self.width), window, cx);
        if width != self.preferred_width {
            self.preferred_width = width;
            cx.notify();
        }
        div().w(px(width.max(self.width))).h(px(height)).child(form)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_kept_and_fitted() {
        let options = GeneralOptions {
            save_when_idle: true,
            idle_seconds: 20,
            save_on_deactivation: false,
            sync_on_activation: false,
            sync_in_background: false,
            process_closing: ProcessClosing::Disconnect,
        };
        assert_eq!(GeneralOptions::load(&options.json()), options);
        assert_eq!(GeneralOptions::load(&Value::Null), GeneralOptions::default());
        assert_eq!(GeneralOptions::load(&json!({"inactiveTimeout": 0})).idle_seconds, 1);
        assert_eq!(GeneralOptions::load(&json!({"inactiveTimeout": 999})).idle_seconds, 300);
    }
}
