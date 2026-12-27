// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/update-checker/src/com/intellij/openapi/updateSettings/impl/UpdateSettingsConfigurable.kt
// - platform/platform-impl/src/com/intellij/openapi/updateSettings/impl/UpdateSettings.java

//! The Appearance & Behavior > System Settings > Updates page (`UpdateSettingsConfigurable`). There is no choice of a channel:
//! each has a Jolt of its own.

use std::rc::Rc;

use gpui::{App, Context, Global, IntoElement, ParentElement, Render, SharedString, Styled, Window, div, px};
use jolt_ui::button::Button;
use jolt_ui::checkbox::CheckBox;
use jolt_ui::date_format::pretty_date;
use serde_json::{Value, json};

use crate::AppProperties;
use crate::form::{Cell, Row, SMALL_ROW_GAP, layout};
use crate::text::{control_text, message, text};

const IDE: &str = "messages.IdeBundle";
/// Where the options are kept: not with the settings, which may be shared between computers (`RoamingType.DISABLED`).
const PROPERTY: &str = "updates";

pub const ID: &str = "preferences.updates";

/// `UpdateSettings`.
#[derive(Clone, Debug, PartialEq)]
pub struct UpdateOptions {
    /// `isCheckNeeded`.
    pub check: bool,
    /// `ignoredBuildNumbers`: the versions that the user skipped.
    pub ignored: Vec<String>,
    /// `lastTimeChecked`, in seconds; none before the first check.
    pub last_checked: Option<i64>,
    /// `lastBuildChecked`: the version that ran then.
    pub last_version: Option<String>,
}

impl Default for UpdateOptions {
    fn default() -> Self {
        Self { check: true, ignored: Vec::new(), last_checked: None, last_version: None }
    }
}

impl Global for UpdateOptions {}

impl UpdateOptions {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }

    /// Changes the options and keeps them.
    pub fn change(change: impl FnOnce(&mut Self), cx: &mut App) {
        let mut options = Self::get(cx);
        change(&mut options);
        AppProperties::set(PROPERTY, options.json());
        cx.set_global(options);
    }

    pub(crate) fn load() -> Self {
        Self::from_json(&AppProperties::get(PROPERTY).unwrap_or_default())
    }

    fn from_json(value: &Value) -> Self {
        let ignored = value["ignored"].as_array().into_iter().flatten().filter_map(Value::as_str);
        Self {
            check: value["check"].as_bool().unwrap_or(true),
            ignored: ignored.map(str::to_owned).collect(),
            last_checked: value["lastChecked"].as_i64(),
            last_version: value["lastVersion"].as_str().map(str::to_owned),
        }
    }

    fn json(&self) -> Value {
        json!({ "check": self.check, "ignored": self.ignored, "lastChecked": self.last_checked, "lastVersion": self.last_version })
    }
}

/// What the page shows and asks of the part of Jolt that updates it.
#[derive(Clone)]
pub struct UpdateService {
    /// The name and version (`getFullProductName`, `getFullVersion`), and what it was built from.
    pub version: SharedString,
    pub build: SharedString,
    /// What updates this Jolt in place of itself (`ExternalUpdateManager`), if something does.
    pub updated_by: Option<SharedString>,
    /// `UpdateChecker.updateAndShowResult`, over this window. None if Jolt doesn't update itself.
    pub check: Option<Rc<dyn Fn(&mut Window, &mut App)>>,
}

impl Global for UpdateService {}

/// The page's texts, for the settings search.
pub(crate) fn search_hits(cx: &mut App) -> Vec<SharedString> {
    let keys = ["updates.settings.current.version", "updates.settings.checkbox", "updates.settings.check.now.button"];
    keys.map(|key| message(IDE, key, cx)).into()
}

pub struct UpdatesPage {
    check: bool,
    width: f32,
    preferred_width: f32,
}

impl UpdatesPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        // A check changes when the last one was.
        cx.observe_global::<UpdateOptions>(|_, cx| cx.notify()).detach();
        Self { check: UpdateOptions::get(cx).check, width: 0., preferred_width: 0. }
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    pub fn preferred_width(&self) -> f32 {
        self.preferred_width
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        self.check != UpdateOptions::get(cx).check
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        let check = self.check;
        UpdateOptions::change(|options| options.check = check, cx);
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.check = UpdateOptions::get(cx).check;
        cx.notify();
    }

    fn checkbox(&self, enabled: bool, window: &Window, cx: &mut Context<Self>) -> Cell {
        let text = message(IDE, "updates.settings.checkbox", cx);
        let width = CheckBox::width(&text, window, cx);
        let page = cx.weak_entity();
        let check =
            CheckBox::new("updates-check", text.clone(), self.check && enabled).enabled(enabled).on_toggle(move |checked, _, cx| {
                page.update(cx, |page, cx| {
                    page.check = checked;
                    cx.notify();
                })
                .ok();
            });
        Cell::checkbox(check, width).searchable(text)
    }
}

/// `updateLastCheckedLabel`.
fn last_checked(options: &UpdateOptions, cx: &mut App) -> SharedString {
    let time = match options.last_checked {
        Some(time) => pretty_date(time, &chrono::Local::now()).into(),
        None => message(IDE, "updates.last.check.never", cx),
    };
    text(IDE, "updates.settings.last.check", &[&time], cx)
}

impl Render for UpdatesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let options = UpdateOptions::get(cx);
        let service = cx.try_global::<UpdateService>().cloned();
        let mut rows = Vec::new();
        if let Some(service) = &service {
            let current = message(IDE, "updates.settings.current.version", cx);
            let version = Cell::label(format!("{current} {}", service.version), window, cx);
            rows.push(Row::new(vec![version, Cell::comment_right(&service.build, window, cx)]).bottom_gap(SMALL_ROW_GAP));
        }
        let check = service.as_ref().and_then(|service| service.check.clone());
        match service.and_then(|service| service.updated_by) {
            Some(manager) => rows.push(Row::new(vec![Cell::comment(&manager, window, cx)])),
            None => {
                rows.push(Row::new(vec![self.checkbox(check.is_some(), window, cx)]));
                let label = control_text(IDE, "updates.settings.check.now.button", cx);
                let width = Button::width(&label, window, cx);
                let mut button = Button::new("updates-check-now", label.clone()).enabled(check.is_some());
                if let Some(check) = check {
                    button = button.on_click(move |_, window, cx| check(window, cx));
                }
                let last = last_checked(&options, cx);
                let last = Cell::comment_right(&last, window, cx);
                let last = match options.last_checked {
                    Some(time) => last.tooltip("updates-last-check", jolt_ui::date_format::date_time_with_seconds(time)),
                    None => last,
                };
                rows.push(Row::new(vec![Cell::button(button, label, width), last]).top_gap(SMALL_ROW_GAP).bottom_gap(SMALL_ROW_GAP));
            }
        }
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
    fn options_are_kept() {
        let options = UpdateOptions {
            check: false,
            ignored: vec!["0.2.0".into()],
            last_checked: Some(1_800_000_000),
            last_version: Some("0.1.0".into()),
        };
        assert_eq!(UpdateOptions::from_json(&options.json()), options);
        assert_eq!(UpdateOptions::from_json(&Value::Null), UpdateOptions::default());
    }
}
