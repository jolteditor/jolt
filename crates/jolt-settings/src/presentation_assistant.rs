// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/presentation-assistant/src/com/intellij/platform/ide/impl/presentationAssistant/KeymapKind.kt
// - platform/platform-impl/presentation-assistant/src/com/intellij/platform/ide/impl/presentationAssistant/PresentationAssistant.kt
// - platform/platform-impl/presentation-assistant/src/com/intellij/platform/ide/impl/presentationAssistant/PresentationAssistantSettings.kt

//! What the Presentation Assistant shows of the actions that are done, and how.

use std::time::Duration;

use gpui::{App, Global, SharedString};
use jolt_actions::{DEFAULT_KEYMAP, MAC_KEYMAP};
use jolt_ui::action_info_popup::{ActionInfoOptions, Alignment, PopupSize};

use crate::text::text;
use crate::{AppProperties, KeymapSchemes};

/// A keymap whose shortcuts are shown (`KeymapKind`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeymapKind {
    pub name: String,
    pub display_name: SharedString,
    /// What its shortcuts say below them at first.
    pub default_label: SharedString,
    pub is_mac: bool,
}

impl KeymapKind {
    pub fn of(name: &str, cx: &App) -> Self {
        let message = |key: &str| text("messages.IdeBundle", key, &[], cx);
        let is_mac = ["macOS", "Mac OS", "OSX"].iter().any(|part| name.contains(part));
        let mac = "presentation.assistant.configurable.keymap.mac";
        let (display_name, default_label) = match name {
            MAC_KEYMAP => (message(mac), message(mac)),
            DEFAULT_KEYMAP => {
                (message("presentation.assistant.configurable.keymap.win"), message("presentation.assistant.configurable.keymap.win.label"))
            }
            _ => {
                let shown: SharedString = KeymapSchemes::get(cx).presentable_name(name).into();
                (shown.clone(), if is_mac { message(mac) } else { shown })
            }
        };
        Self { name: name.to_owned(), display_name, default_label, is_mac }
    }
}

/// `KeymapKind.defaultForOS`.
pub const MAIN_KEYMAP: &str = if cfg!(target_os = "macos") { MAC_KEYMAP } else { DEFAULT_KEYMAP };
/// `KeymapKind.getAlternativeKind`.
pub const ADDITIONAL_KEYMAP: &str = if cfg!(target_os = "macos") { DEFAULT_KEYMAP } else { MAC_KEYMAP };

/// A keymap and what its shortcuts say below them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShownKeymap {
    pub name: String,
    /// None for that of the system's keymap ([`Self::label`]).
    pub label: Option<String>,
}

impl ShownKeymap {
    fn new(name: &str) -> Self {
        Self { name: name.to_owned(), label: None }
    }
}

/// `PresentationAssistantSettings`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresentationAssistant {
    /// Whether it shows what is done.
    pub is_on: bool,
    pub popups: ActionInfoOptions,
    pub keymap: ShownKeymap,
    pub shows_additional: bool,
    pub additional: ShownKeymap,
}

impl Global for PresentationAssistant {}

impl Default for PresentationAssistant {
    fn default() -> Self {
        Self {
            is_on: false,
            popups: ActionInfoOptions::default(),
            keymap: ShownKeymap::new(MAIN_KEYMAP),
            shows_additional: false,
            additional: ShownKeymap::new(ADDITIONAL_KEYMAP),
        }
    }
}

impl PresentationAssistant {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }

    /// Changes them, and stores what has changed.
    pub fn change(cx: &mut App, change: impl FnOnce(&mut Self)) {
        let before = Self::get(cx);
        let mut options = before.clone();
        change(&mut options);
        if options != before {
            options.store(&before);
            cx.set_global(options);
        }
    }

    pub fn label(&self, cx: &App) -> SharedString {
        Self::label_of(&self.keymap, MAIN_KEYMAP, cx)
    }

    pub fn additional_label(&self, cx: &App) -> SharedString {
        Self::label_of(&self.additional, ADDITIONAL_KEYMAP, cx)
    }

    fn label_of(keymap: &ShownKeymap, default: &str, cx: &App) -> SharedString {
        keymap.label.clone().map_or_else(|| KeymapKind::of(default, cx).default_label, Into::into)
    }

    fn stored() -> Self {
        let get = |name: &str| AppProperties::get(&key(name));
        let is_on = |name: &str| get(name).and_then(|value| value.as_bool()).unwrap_or(false);
        let text = |name: &str| get(name).and_then(|value| value.as_str().map(str::to_owned));
        let number = |name: &str| get(name).and_then(|value| value.as_i64());
        let default = ActionInfoOptions::default();
        let delta = || Some((i32::try_from(number(DELTA_X)?).ok()?, i32::try_from(number(DELTA_Y)?).ok()?));
        Self {
            is_on: is_on(IS_ON),
            popups: ActionInfoOptions {
                size: text(SIZE).and_then(|stored| find(&SIZES, &stored)).unwrap_or(default.size),
                alignment: text(ALIGNMENT).and_then(|stored| find(&ALIGNMENTS, &stored)).unwrap_or(default.alignment),
                delta: delta(),
                duration: number(DURATION).and_then(|millis| u64::try_from(millis).ok()).map_or(default.duration, Duration::from_millis),
            },
            keymap: ShownKeymap { name: text(KEYMAP).unwrap_or(MAIN_KEYMAP.to_owned()), label: text(LABEL) },
            shows_additional: is_on(SHOWS_ADDITIONAL),
            additional: ShownKeymap { name: text(ADDITIONAL).unwrap_or(ADDITIONAL_KEYMAP.to_owned()), label: text(ADDITIONAL_LABEL) },
        }
    }

    fn store(&self, before: &Self) {
        let values = |options: &Self| {
            let popups = options.popups;
            let (x, y) = popups.delta.unzip();
            [
                (IS_ON, options.is_on.into()),
                (SIZE, name(&SIZES, popups.size).into()),
                (ALIGNMENT, name(&ALIGNMENTS, popups.alignment).into()),
                (DELTA_X, x.into()),
                (DELTA_Y, y.into()),
                (DURATION, (popups.duration.as_millis() as u64).into()),
                (KEYMAP, options.keymap.name.clone().into()),
                (LABEL, options.keymap.label.clone().into()),
                (SHOWS_ADDITIONAL, options.shows_additional.into()),
                (ADDITIONAL, options.additional.name.clone().into()),
                (ADDITIONAL_LABEL, options.additional.label.clone().into()),
            ]
        };
        let values = values(self).into_iter().zip(values(before)).filter(|(now, before): &(_, _)| now != before);
        for ((name, value), _) in values {
            AppProperties::set(&key(name), value);
        }
    }
}

const IS_ON: &str = "showActionDescriptions";
const SIZE: &str = "popupSize";
const ALIGNMENT: &str = "popupAlignment";
const DELTA_X: &str = "deltaX";
const DELTA_Y: &str = "deltaY";
const DURATION: &str = "popupDurationMillis";
const KEYMAP: &str = "mainKeymapName";
const LABEL: &str = "mainKeymapLabel";
const SHOWS_ADDITIONAL: &str = "showAlternativeKeymap";
const ADDITIONAL: &str = "alternativeKeymapName";
const ADDITIONAL_LABEL: &str = "alternativeKeymapLabel";

const SIZES: [(PopupSize, &str); 3] = [(PopupSize::Small, "SMALL"), (PopupSize::Medium, "MEDIUM"), (PopupSize::Large, "LARGE")];
const ALIGNMENTS: [(Alignment, &str); 6] = [
    (Alignment::TopLeft, "TOP_LEFT"),
    (Alignment::TopCenter, "TOP_CENTER"),
    (Alignment::TopRight, "TOP_RIGHT"),
    (Alignment::BottomLeft, "BOTTOM_LEFT"),
    (Alignment::BottomCenter, "BOTTOM_CENTER"),
    (Alignment::BottomRight, "BOTTOM_RIGHT"),
];

fn find<T: Copy>(names: &[(T, &str)], stored: &str) -> Option<T> {
    names.iter().find(|(_, name)| *name == stored).map(|(value, _)| *value)
}

fn name<T: Copy + PartialEq>(names: &[(T, &'static str)], value: T) -> &'static str {
    names.iter().find(|(each, _)| *each == value).map_or("", |(_, name)| name)
}

/// `presentationAssistantKey`.
fn key(name: &str) -> String {
    format!("presentationAssistant.{name}")
}

pub(crate) fn load(cx: &mut App) {
    cx.set_global(PresentationAssistant::stored());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn keeps_what_is_changed(cx: &mut gpui::TestAppContext) {
        let folder = tempfile::tempdir().expect("a folder");
        crate::storage::use_test_folder(folder.path().join("settings"));
        cx.update(|cx| {
            load(cx);
            assert_eq!(PresentationAssistant::get(cx), PresentationAssistant::default());
            let popups = ActionInfoOptions {
                size: PopupSize::Large,
                alignment: Alignment::TopLeft,
                delta: Some((-3, 40)),
                duration: Duration::from_secs(9),
            };
            let changed = PresentationAssistant {
                is_on: true,
                popups,
                keymap: ShownKeymap { name: "Emacs".into(), label: Some("Emacs".into()) },
                shows_additional: true,
                additional: ShownKeymap { name: "Eclipse".into(), label: Some(String::new()) },
            };
            PresentationAssistant::change(cx, |options| *options = changed.clone());
            assert_eq!(PresentationAssistant::stored(), changed);
            // Another place in the menu takes the offset away.
            PresentationAssistant::change(cx, |options| options.popups.delta = None);
            assert_eq!(PresentationAssistant::stored().popups.delta, None);
        });
    }
}
